package main

// Docker containers over the Engine API's unix socket. Reads are GET (listing, stats);
// writes require a signed action. Socket access is root-equivalent on most hosts, which is why the
// Containers scope is off unless the user ticks it.

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"
)

type publishedPort struct {
	IP         string `json:"ip,omitempty"`
	PublicPort int    `json:"publicPort"`
	Type       string `json:"type"`
}

type Container struct {
	FinishedAt int64   `json:"finishedAt,omitempty"`
	ID         string  `json:"id"`
	Name       string  `json:"name"`
	Image      string  `json:"image"`
	State      string  `json:"state"`
	Status     string  `json:"status"`
	Created    int64   `json:"created"`
	Project    string  `json:"project,omitempty"`
	Service    string  `json:"service,omitempty"`
	Dir        string  `json:"dir,omitempty"` // where `docker compose up` ran, for updating the stack over SSH
	CPU        float64 `json:"cpu"`           // % of one core
	Mem        uint64  `json:"mem"`
	Limit      uint64  `json:"limit"`
	RX         float64 `json:"rx"`
	TX         float64 `json:"tx"`

	Ports []publishedPort `json:"ports,omitempty"`
}

type Docker struct {
	finished       map[string]finished
	diskMu         sync.Mutex
	diskRefreshing bool
	disk           *DockerDisk
	diskAt         time.Time
	diskErr        error
	client         *http.Client
	sock           string
	prev           map[string][4]uint64 // id -> cpu, system cpu, rx, tx
	prevAt         map[string]time.Time
}

func NewDocker() *Docker {
	return &Docker{prev: map[string][4]uint64{}, prevAt: map[string]time.Time{}}
}

func dockerSockets() []string {
	list := []string{}
	if h := os.Getenv("DOCKER_HOST"); strings.HasPrefix(h, "unix://") {
		list = append(list, strings.TrimPrefix(h, "unix://"))
	}
	list = append(list, "/var/run/docker.sock", "/run/docker.sock", "/run/podman/podman.sock")
	if home, err := os.UserHomeDir(); err == nil {
		list = append(list, filepath.Join(home, ".orbstack/run/docker.sock"), filepath.Join(home, ".docker/run/docker.sock"), filepath.Join(home, ".colima/default/docker.sock"))
	}
	return list
}

func (d *Docker) connect() error {
	if d.client != nil {
		return nil
	}
	for _, s := range dockerSockets() {
		if _, err := os.Stat(s); err == nil {
			sock := s
			d.sock = s
			d.client = &http.Client{Timeout: 5 * time.Second, Transport: &http.Transport{
				IdleConnTimeout: 30 * time.Second,
				DialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
					return (&net.Dialer{}).DialContext(ctx, "unix", sock)
				},
			}}
			return nil
		}
	}
	return errors.New("no Docker socket found")
}

const diskUsagePath = "/system/df?type=image&type=container&type=build-cache"

var errDiskBusy = errors.New("disk usage operation is already running")

func dockerGet(client *http.Client, path string, v any) error {
	r, err := client.Get("http://docker" + path)
	if err != nil {
		return err
	}
	defer r.Body.Close()
	if r.StatusCode != 200 {
		if path == diskUsagePath {
			var body struct{ Message string }
			if json.NewDecoder(io.LimitReader(r.Body, 4096)).Decode(&body) == nil && strings.Contains(strings.ToLower(body.Message), errDiskBusy.Error()) {
				return errDiskBusy
			}
		}
		return fmt.Errorf("docker answered %d", r.StatusCode)
	}
	return json.NewDecoder(io.LimitReader(r.Body, 8<<20)).Decode(v)
}

// Signed actions only. Prunes return a report and can take several minutes.
func (d *Docker) post(path string, result any) error {
	if err := d.connect(); err != nil {
		return err
	}
	c := *d.client
	c.Timeout = 30 * time.Second // stop waits up to 10 s for the container to exit
	if result != nil {
		c.Timeout = pruneTimeout
	}
	r, err := c.Post("http://docker"+path, "application/json", nil)
	if err != nil {
		return err
	}
	defer r.Body.Close()
	if r.StatusCode >= 300 && r.StatusCode != 304 { // 304: already in that state
		return fmt.Errorf("docker answered %d", r.StatusCode)
	}
	if result != nil {
		return json.NewDecoder(io.LimitReader(r.Body, 8<<20)).Decode(result)
	}
	return nil
}

func (d *Docker) Containers() ([]Container, error) {
	if err := d.connect(); err != nil {
		return nil, err
	}
	var list []struct {
		Id, Image, State, Status string
		Ports                    []publishedPort
		Names                    []string
		Created                  int64
		Labels                   map[string]string
	}
	if err := dockerGet(d.client, "/containers/json?all=1", &list); err != nil {
		d.client = nil
		return nil, err
	}
	out := make([]Container, len(list))
	next := map[string]finished{}
	var wg sync.WaitGroup
	var mu sync.Mutex
	finishes := make([]finished, len(list))
	for i, c := range list {
		name := c.Id[:min(12, len(c.Id))]
		if len(c.Names) > 0 {
			name = strings.TrimPrefix(c.Names[0], "/")
		}
		out[i] = Container{ID: c.Id, Name: name, Image: c.Image, State: c.State, Status: c.Status, Created: c.Created,
			Project: c.Labels["com.docker.compose.project"], Service: c.Labels["com.docker.compose.service"], Dir: c.Labels["com.docker.compose.project.working_dir"]}
		for _, port := range c.Ports {
			if port.PublicPort > 0 {
				if ip := net.ParseIP(port.IP); ip != nil {
					port.IP = ip.String()
				}
				out[i].Ports = append(out[i].Ports, port)
			}
		}
		if c.State != "running" && c.State != "" && containerRe.MatchString(c.Id) {
			cached, ok := d.finished[c.Id]
			if ok && cached.state == c.State && time.Since(cached.checked) < 10*time.Minute {
				finishes[i] = cached
			} else {
				wg.Add(1)
				go func() {
					defer wg.Done()
					f, err := d.inspectFinish(c.Id, c.State)
					if err == nil {
						finishes[i] = f
					}
				}()
			}
			continue
		}
		if c.State != "running" || c.Labels["io.kubernetes.docker.type"] == "podsandbox" {
			continue
		}
		wg.Add(1)
		go func(i int, id string) {
			defer wg.Done()
			var s struct {
				CPUStats struct {
					CPUUsage struct {
						TotalUsage uint64 `json:"total_usage"`
					} `json:"cpu_usage"`
					SystemUsage uint64 `json:"system_cpu_usage"`
					OnlineCPUs  uint64 `json:"online_cpus"`
				} `json:"cpu_stats"`
				MemoryStats struct {
					Usage uint64            `json:"usage"`
					Limit uint64            `json:"limit"`
					Stats map[string]uint64 `json:"stats"`
				} `json:"memory_stats"`
				Networks map[string]struct {
					RX uint64 `json:"rx_bytes"`
					TX uint64 `json:"tx_bytes"`
				} `json:"networks"`
			}
			if dockerGet(d.client, "/containers/"+id+"/stats?stream=false&one-shot=true", &s) != nil {
				return
			}
			var rx, tx uint64
			for _, n := range s.Networks {
				rx += n.RX
				tx += n.TX
			}
			now := time.Now()
			mu.Lock()
			defer mu.Unlock()
			cur := [4]uint64{s.CPUStats.CPUUsage.TotalUsage, s.CPUStats.SystemUsage, rx, tx}
			prev, ok := d.prev[id]
			secs := now.Sub(d.prevAt[id]).Seconds()
			d.prev[id], d.prevAt[id] = cur, now
			c := &out[i]
			c.Mem, c.Limit = withoutCache(s.MemoryStats.Usage, s.MemoryStats.Stats), s.MemoryStats.Limit
			if ok && cur[1] > prev[1] && cur[0] >= prev[0] {
				c.CPU = float64(cur[0]-prev[0]) / float64(cur[1]-prev[1]) * float64(max(1, s.CPUStats.OnlineCPUs)) * 100
				c.RX, c.TX = rate(rx, prev[2], secs), rate(tx, prev[3], secs)
			}
		}(i, c.Id)
	}
	wg.Wait()
	for i, f := range finishes {
		if f.state != "" {
			next[out[i].ID] = f
			out[i].FinishedAt = f.at
		}
	}
	d.finished = next
	live := map[string]bool{}
	for _, c := range list {
		live[c.Id] = true
	}
	for id := range d.prev { // forget containers that are gone
		if !live[id] {
			delete(d.prev, id)
			delete(d.prevAt, id)
		}
	}
	return out, nil
}

// As docker stats does it: total_inactive_file covers the whole tree and exists only on cgroup v1,
// where inactive_file is the container's top group alone.
func withoutCache(usage uint64, stats map[string]uint64) uint64 {
	cache, ok := stats["total_inactive_file"]
	if !ok {
		cache = stats["inactive_file"]
	}
	if cache < usage {
		return usage - cache
	}
	return usage
}

type diskBucket struct {
	Total       int64 `json:"total,omitempty"`
	Reclaimable int64 `json:"reclaimable,omitempty"`
}
type DockerDisk struct {
	Images     diskBucket `json:"images,omitempty"`
	Containers diskBucket `json:"containers,omitempty"`
	BuildCache diskBucket `json:"buildCache,omitempty"`
}
type engineDF struct {
	LayersSize int64
	Images     []struct {
		Id         string
		Size       int64
		SharedSize int64
	}
	Containers []struct {
		ImageID, State string
		SizeRw         int64
	}
	BuildCache []struct {
		Size          int64
		InUse, Shared bool
	}
}

func (df *engineDF) summary() *DockerDisk {
	out := &DockerDisk{}
	images := map[string]bool{}
	for _, c := range df.Containers {
		images[c.ImageID] = true
		size := max(0, c.SizeRw)
		out.Containers.Total += size
		if c.State != "running" && c.State != "paused" && c.State != "restarting" {
			out.Containers.Reclaimable += size
		}
	}
	for _, i := range df.Images {
		out.Images.Total += max(0, i.Size)
		if !images[i.Id] {
			// ponytail: subtracting shared bytes misses layers shared only between unused images
			out.Images.Reclaimable += max(0, i.Size-max(0, i.SharedSize))
		}
	}
	if df.LayersSize > 0 { // older Podman always says 0
		out.Images.Total = df.LayersSize
	}
	for _, b := range df.BuildCache {
		size := max(0, b.Size)
		out.BuildCache.Total += size
		if !b.InUse && !b.Shared { // shared bytes stay with the image that has them
			out.BuildCache.Reclaimable += size
		}
	}
	return out
}

// Return the last completed sample while a stale cache refreshes in the background.
func (d *Docker) diskUsage() (*DockerDisk, error) {
	d.diskMu.Lock()
	defer d.diskMu.Unlock()
	interval := 10 * time.Minute
	if d.diskErr != nil {
		interval = time.Minute
	}
	if !d.diskRefreshing && time.Since(d.diskAt) >= interval {
		d.diskRefreshing = true
		client := &http.Client{Transport: d.client.Transport, Timeout: 30 * time.Second}
		go func() {
			var df engineDF
			err := dockerGet(client, diskUsagePath, &df)
			var sample *DockerDisk
			if err == nil {
				sample = df.summary()
			}
			d.diskMu.Lock()
			defer d.diskMu.Unlock()
			if sample != nil {
				d.disk = sample
			}
			d.diskAt, d.diskErr, d.diskRefreshing = time.Now(), err, false
		}()
	}
	if d.diskErr == errDiskBusy {
		return d.disk, nil
	}
	return d.disk, d.diskErr
}

type finished struct {
	checked time.Time
	state   string
	at      int64
}

func (d *Docker) inspectFinish(id, state string) (finished, error) {
	var body struct{ State struct{ FinishedAt string } }
	if err := dockerGet(d.client, "/containers/"+id+"/json", &body); err != nil {
		return finished{}, err
	}
	at, err := time.Parse(time.RFC3339Nano, body.State.FinishedAt)
	if err != nil {
		return finished{}, err
	}
	return finished{checked: time.Now(), state: state, at: max(0, at.Unix())}, nil
}

func (d *Docker) prune(path string) (uint64, error) {
	var body struct{ SpaceReclaimed *uint64 }
	if err := d.post(path, &body); err != nil {
		return 0, err
	}
	if body.SpaceReclaimed == nil {
		return 0, errors.New("missing SpaceReclaimed")
	}
	return *body.SpaceReclaimed, nil
}

const pruneTimeout = 4 * time.Minute

var prunePaths = map[string]string{
	"docker-prune-images":     "/images/prune?filters=" + url.QueryEscape(`{"dangling":["false"]}`),
	"docker-prune-dangling":   "/images/prune?filters=" + url.QueryEscape(`{"dangling":["true"]}`),
	"docker-prune-build":      "/build/prune?all=true",
	"docker-prune-containers": "/containers/prune",
}

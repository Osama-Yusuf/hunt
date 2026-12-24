package main

import (
	"encoding/json"
	"testing"
)

func TestDockerMemory(t *testing.T) {
	for name, tc := range map[string]struct {
		usage uint64
		stats map[string]uint64
		want  uint64
	}{
		"v1, cache in child groups": {1000, map[string]uint64{"inactive_file": 10, "total_inactive_file": 400}, 600},
		"v2":                        {1000, map[string]uint64{"inactive_file": 400}, 600},
		"cache past usage":          {1000, map[string]uint64{"inactive_file": 1200}, 1000},
		"no breakdown":              {1000, nil, 1000},
	} {
		if got := withoutCache(tc.usage, tc.stats); got != tc.want {
			t.Errorf("%s: %d", name, got)
		}
	}
}

func TestSharedBuildCacheIsNotReclaimable(t *testing.T) {
	var df engineDF
	body := `{"BuildCache":[{"Size":4},{"Size":6,"InUse":true},{"Size":90,"Shared":true},{"Size":9,"Shared":true,"InUse":true}]}`
	if err := json.Unmarshal([]byte(body), &df); err != nil {
		t.Fatal(err)
	}
	if got := df.summary().BuildCache; got != (diskBucket{109, 4}) {
		t.Fatal(got)
	}
}

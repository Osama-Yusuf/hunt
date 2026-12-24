package main

import "testing"

func TestHostTicks(t *testing.T) {
	a, err := hostTicks()
	if err != nil || a[0] == 0 || a[2] == 0 {
		t.Fatal(a, err)
	}
	c := NewCollector()
	c.prevCPU, c.prevTicks = [2]uint64{100, 1000}, [4]uint32{a[0], a[1], a[2] - 1_000_000, a[3]}
	if u, err := c.cpu(1); err != nil || u.Usage > 5 {
		t.Fatal(u, err)
	}
}

func TestTicksWrapAt32Bits(t *testing.T) {
	c := NewCollector()
	c.prevCPU, c.prevTicks = [2]uint64{100, 1000}, [4]uint32{1<<32 - 10, 0, 1<<32 - 30, 0}
	if got := c.ticked([4]uint32{15, 0, 45, 0}); got != 25 { // 25 busy, 75 idle
		t.Fatal(got)
	}
}

func TestTunnelTrafficIsTheCards(t *testing.T) {
	rows := `Name       Mtu   Network       Address            Ipkts Ierrs     Ibytes    Opkts Oerrs     Obytes  Coll
en0        1500  <Link#12>   02:00:00:00:00:01        9     0       9000        9     0        900     0
en0        1500  192.0.2       192.0.2.7              9     -       9000        9     -        900     -
utun4      1380  <Link#20>                            8     0       8000        8     0        800     0
utun5      1380  <Link#21>                            0     0          0        0     0          0     0
`
	addrs := func(name string) []string {
		if name == "utun5" {
			return nil // macOS keeps idle ones around
		}
		return []string{"192.0.2.7"}
	}
	got := NewCollector().netRows(rows, 1, addrs)
	if len(got) != 2 || got[0].Name != "en0" || got[0].Virtual || got[1].Name != "utun4" || !got[1].Virtual {
		t.Fatal(got)
	}
}

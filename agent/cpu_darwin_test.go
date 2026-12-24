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

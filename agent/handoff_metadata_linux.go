package main

// The Linux ACL is already included in the xattr comparison.
func platformACL(fd int) ([]byte, error) { return nil, nil }

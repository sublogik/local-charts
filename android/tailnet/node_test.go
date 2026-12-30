package main

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"testing"

	"tailscale.com/ipn"
)

func key(b byte) []byte { return bytes.Repeat([]byte{b}, 32) }

func TestStoreKeepsWhatWasWrittenAndNothingInTheClear(t *testing.T) {
	path := filepath.Join(t.TempDir(), "node.bin")
	s, err := openStore(path, key(1))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := s.ReadState("a"); !errors.Is(err, ipn.ErrStateNotExist) {
		t.Fatal(err)
	}
	for _, v := range []string{"privkey:first", "privkey:second"} {
		if err := s.WriteState("a", []byte(v)); err != nil {
			t.Fatal(err)
		}
	}
	file, _ := os.ReadFile(path)
	if len(file) == 0 || bytes.Contains(file, []byte("privkey")) {
		t.Fatal("clear")
	}
	again, err := openStore(path, key(1))
	if err != nil {
		t.Fatal(err)
	}
	if v, err := again.ReadState("a"); err != nil || string(v) != "privkey:second" {
		t.Fatal(string(v), err)
	}
	if left, _ := filepath.Glob(filepath.Join(filepath.Dir(path), "*.tmp")); len(left) != 0 {
		t.Fatal(left)
	}
}

func TestStoreDoesNotOpenOrReplaceWhatItCannotRead(t *testing.T) {
	path := filepath.Join(t.TempDir(), "node.bin")
	s, _ := openStore(path, key(1))
	if err := s.WriteState("a", []byte("v")); err != nil {
		t.Fatal(err)
	}
	good, _ := os.ReadFile(path)
	if _, err := openStore(path, key(2)); err == nil {
		t.Fatal("another key")
	}
	for size := range good {
		os.WriteFile(path, good[:size], 0o600)
		if _, err := openStore(path, key(1)); err == nil {
			t.Fatal("torn at", size)
		}
	}
	if left, _ := os.ReadFile(path); len(left) != len(good)-1 {
		t.Fatal("replaced")
	}
}

func TestOpenTakesTailscaleAddressesOnly(t *testing.T) {
	for _, ip := range []string{"100.64.0.1", "100.127.255.254", "fd7a:115c:a1e0::1"} {
		if _, ok := target(ip, 21900); !ok {
			t.Error(ip)
		}
	}
	for _, ip := range []string{"", "pc", "100.63.0.1", "100.128.0.1", "192.168.1.2", "127.0.0.1", "8.8.8.8",
		"fd7a:115c:a1e1::1", "fd7a:115c:a1e0::1%wlan0", "::ffff:100.64.0.1"} {
		if _, ok := target(ip, 21900); ok {
			t.Error(ip)
		}
	}
	for _, port := range []int{-1, 0, 80, 1023, 65536} {
		if _, ok := target("100.64.0.1", port); ok {
			t.Error(port)
		}
	}
	if got := open("100.64.0.1", 21900, 10); got != failed {
		t.Error("open without a node", got)
	}
}

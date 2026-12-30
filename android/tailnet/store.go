package main

import (
	"bytes"
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"encoding/gob"
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"sync"

	"tailscale.com/ipn"
)

// sealed keeps everything Tailscale wants to keep, its keys included, in one file that only the key from
// the Android Keystore opens. The key is held in memory and never written here.
type sealed struct {
	path string
	aead cipher.AEAD

	mu     sync.Mutex
	values map[string][]byte
}

var errState = errors.New("state")

// The file is bound to its use, so that no other sealed file can be put in its place.
var purpose = []byte("lc.tailnet.v1")

// openStore reads the file, or starts empty where there is none. A file that does not open is an error and
// is left alone: starting over would sign the phone out without a word.
func openStore(path string, key []byte) (*sealed, error) {
	block, err := aes.NewCipher(key)
	if err != nil || len(key) != 32 {
		return nil, errState
	}
	aead, err := cipher.NewGCM(block)
	if err != nil {
		return nil, errState
	}
	s := &sealed{path: path, aead: aead, values: map[string][]byte{}}
	file, err := os.ReadFile(path)
	if errors.Is(err, fs.ErrNotExist) {
		return s, nil
	}
	if err != nil || len(file) < aead.NonceSize() {
		return nil, errState
	}
	plain, err := aead.Open(nil, file[:aead.NonceSize()], file[aead.NonceSize():], purpose)
	if err != nil {
		return nil, errState
	}
	defer clear(plain)
	if gob.NewDecoder(bytes.NewReader(plain)).Decode(&s.values) != nil {
		return nil, errState
	}
	return s, nil
}

func (s *sealed) ReadState(id ipn.StateKey) ([]byte, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	value, ok := s.values[string(id)]
	if !ok {
		return nil, ipn.ErrStateNotExist
	}
	return bytes.Clone(value), nil
}

// WriteState returns once the value is on disk. A crash in between leaves the file as it was.
func (s *sealed) WriteState(id ipn.StateKey, value []byte) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	before, had := s.values[string(id)]
	if had && bytes.Equal(before, value) {
		return nil
	}
	if value == nil {
		delete(s.values, string(id))
	} else {
		s.values[string(id)] = bytes.Clone(value)
	}
	err := s.save()
	if err != nil {
		if had {
			s.values[string(id)] = before
		} else {
			delete(s.values, string(id))
		}
	}
	return err
}

func (s *sealed) save() error {
	var plain bytes.Buffer
	if gob.NewEncoder(&plain).Encode(s.values) != nil {
		return errState
	}
	defer clear(plain.Bytes())
	nonce := make([]byte, s.aead.NonceSize())
	rand.Read(nonce)
	file := s.aead.Seal(nonce, nonce, plain.Bytes(), purpose)
	temp, err := os.CreateTemp(filepath.Dir(s.path), "node-*.tmp")
	if err != nil {
		return errState
	}
	_, err = temp.Write(file)
	if err == nil {
		err = temp.Sync()
	}
	if closed := temp.Close(); err == nil {
		err = closed
	}
	if err == nil {
		err = os.Rename(temp.Name(), s.path)
	}
	if err != nil {
		os.Remove(temp.Name())
		return errState
	}
	return nil
}

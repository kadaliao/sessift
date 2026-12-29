// Package remote reaches the machines that keep the sessions: SSH to each,
// with a key the app makes, and `sessift serve --stdio` there.
package remote

import (
	"crypto/ed25519"
	"crypto/rand"
	"encoding/pem"
	"fmt"
	"net"
	"strings"
	"sync"

	"golang.org/x/crypto/ssh"
)

// Identity is the app's own SSH key.
type Identity struct {
	signer ssh.Signer
	pem    []byte
}

// NewIdentity makes a new ed25519 key.
func NewIdentity(comment string) (*Identity, error) {
	_, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		return nil, err
	}
	block, err := ssh.MarshalPrivateKey(priv, comment)
	if err != nil {
		return nil, err
	}
	return ParseIdentity(pem.EncodeToMemory(block))
}

// ParseIdentity reads a private key in OpenSSH's PEM form.
func ParseIdentity(data []byte) (*Identity, error) {
	signer, err := ssh.ParsePrivateKey(data)
	if err != nil {
		return nil, err
	}
	return &Identity{signer: signer, pem: data}, nil
}

// PEM is the private key, to keep.
func (id *Identity) PEM() []byte { return id.pem }

// AuthorizedKey is the line to add to ~/.ssh/authorized_keys.
func (id *Identity) AuthorizedKey(comment string) string {
	line := strings.TrimSpace(string(ssh.MarshalAuthorizedKey(id.signer.PublicKey())))
	if comment != "" {
		line += " " + comment
	}
	return line
}

// Fingerprint is the public key's SHA256 fingerprint, as ssh-keygen -l
// shows it.
func (id *Identity) Fingerprint() string { return ssh.FingerprintSHA256(id.signer.PublicKey()) }

// HostKeys remembers each machine's host key, the first time it is seen
// (as ssh's StrictHostKeyChecking=accept-new), and refuses one that changed.
type HostKeys struct {
	mu    sync.Mutex
	keys  map[string]string // host:port → authorized_keys form of the key
	saved func(map[string]string)
}

// NewHostKeys starts from the keys known, and calls saved with all of them
// when a new one is learnt.
func NewHostKeys(known map[string]string, saved func(map[string]string)) *HostKeys {
	keys := map[string]string{}
	for k, v := range known {
		keys[k] = v
	}
	return &HostKeys{keys: keys, saved: saved}
}

// HostKeyChangedError is a machine answering with another host key than
// the one remembered: a reinstalled machine, or someone in between.
type HostKeyChangedError struct {
	Addr      string
	Want, Got string // fingerprints
}

// Error says what to do on its first line, which a banner shows; the
// fingerprints follow.
func (e *HostKeyChangedError) Error() string {
	return fmt.Sprintf("主机密钥和上次不一样了：电脑重装过的话，在机器设置里忘记旧的主机密钥；没重装过要当心有人冒充。\n%s 原来的指纹 %s，现在的 %s", e.Addr, e.Want, e.Got)
}

func (h *HostKeys) callback(addr string) ssh.HostKeyCallback {
	return func(_ string, _ net.Addr, key ssh.PublicKey) error {
		got := strings.TrimSpace(string(ssh.MarshalAuthorizedKey(key)))
		h.mu.Lock()
		want, ok := h.keys[addr]
		if !ok {
			h.keys[addr] = got
		}
		all := h.snapshot()
		h.mu.Unlock()
		switch {
		case !ok:
			if h.saved != nil {
				h.saved(all)
			}
			return nil
		case want == got:
			return nil
		}
		wantKey, _, _, _, err := ssh.ParseAuthorizedKey([]byte(want))
		wantFP := "?"
		if err == nil {
			wantFP = ssh.FingerprintSHA256(wantKey)
		}
		return &HostKeyChangedError{Addr: addr, Want: wantFP, Got: ssh.FingerprintSHA256(key)}
	}
}

// Fingerprint is the SHA256 fingerprint of addr's remembered key, or "".
func (h *HostKeys) Fingerprint(addr string) string {
	h.mu.Lock()
	line := h.keys[addr]
	h.mu.Unlock()
	key, _, _, _, err := ssh.ParseAuthorizedKey([]byte(line))
	if err != nil {
		return ""
	}
	return ssh.FingerprintSHA256(key)
}

// Forget drops addr's key, to accept the one it has now.
func (h *HostKeys) Forget(addr string) {
	h.mu.Lock()
	delete(h.keys, addr)
	all := h.snapshot()
	h.mu.Unlock()
	if h.saved != nil {
		h.saved(all)
	}
}

func (h *HostKeys) snapshot() map[string]string {
	all := make(map[string]string, len(h.keys))
	for k, v := range h.keys {
		all[k] = v
	}
	return all
}

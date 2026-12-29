// Package sshtest is a small SSH server that runs each command it is given
// on this computer, through sh: for tests, and for an emulator or a
// simulator to reach in development without turning on Remote Login.
package sshtest

import (
	"crypto/ed25519"
	"crypto/rand"
	"encoding/binary"
	"fmt"
	"io"
	"log"
	"net"
	"os"
	"os/exec"
	"sync"

	"golang.org/x/crypto/ssh"
)

// Server serves SSH on a listener.
type Server struct {
	// Accept reports whether a client's key may sign in; nil takes any.
	Accept func(ssh.PublicKey) bool
	// Env is added to each command's environment.
	Env []string
	// Rewrite, when set, changes each command before it runs.
	Rewrite func(string) string
	// Log, when set, hears what happens.
	Log *log.Logger
	// HostKey is the server's key; nil makes a new one.
	HostKey ed25519.PrivateKey

	ln     net.Listener
	config *ssh.ServerConfig
	wg     sync.WaitGroup
	hostFP string
}

// Start listens on addr ("127.0.0.1:0" for any free port).
func (s *Server) Start(addr string) error {
	priv := s.HostKey
	if priv == nil {
		var err error
		if _, priv, err = ed25519.GenerateKey(rand.Reader); err != nil {
			return err
		}
	}
	host, err := ssh.NewSignerFromKey(priv)
	if err != nil {
		return err
	}
	s.hostFP = ssh.FingerprintSHA256(host.PublicKey())
	s.config = &ssh.ServerConfig{
		PublicKeyCallback: func(meta ssh.ConnMetadata, key ssh.PublicKey) (*ssh.Permissions, error) {
			if s.Accept == nil || s.Accept(key) {
				return nil, nil
			}
			return nil, fmt.Errorf("key %s not accepted", ssh.FingerprintSHA256(key))
		},
	}
	s.config.AddHostKey(host)
	s.ln, err = net.Listen("tcp", addr)
	if err != nil {
		return err
	}
	s.wg.Add(1)
	go s.serve()
	return nil
}

// Addr is where it listens.
func (s *Server) Addr() string { return s.ln.Addr().String() }

// HostFingerprint is its host key's fingerprint.
func (s *Server) HostFingerprint() string { return s.hostFP }

// Close stops listening; connections open go on until they end.
func (s *Server) Close() error {
	err := s.ln.Close()
	s.wg.Wait()
	return err
}

func (s *Server) logf(format string, args ...any) {
	if s.Log != nil {
		s.Log.Printf(format, args...)
	}
}

func (s *Server) serve() {
	defer s.wg.Done()
	for {
		raw, err := s.ln.Accept()
		if err != nil {
			return
		}
		go s.handle(raw)
	}
}

func (s *Server) handle(raw net.Conn) {
	conn, chans, reqs, err := ssh.NewServerConn(raw, s.config)
	if err != nil {
		s.logf("handshake from %s: %v", raw.RemoteAddr(), err)
		return
	}
	s.logf("%s signed in as %s", raw.RemoteAddr(), conn.User())
	go ssh.DiscardRequests(reqs)
	for ch := range chans {
		if ch.ChannelType() != "session" {
			ch.Reject(ssh.UnknownChannelType, "only sessions")
			continue
		}
		channel, requests, err := ch.Accept()
		if err != nil {
			continue
		}
		go s.session(channel, requests)
	}
}

func (s *Server) session(ch ssh.Channel, reqs <-chan *ssh.Request) {
	defer ch.Close()
	for req := range reqs {
		if req.Type != "exec" {
			req.Reply(req.Type == "env", nil)
			continue
		}
		var payload struct{ Command string }
		if err := ssh.Unmarshal(req.Payload, &payload); err != nil {
			req.Reply(false, nil)
			return
		}
		req.Reply(true, nil)
		command := payload.Command
		if s.Rewrite != nil {
			command = s.Rewrite(command)
		}
		s.logf("exec %s", command)
		code := s.run(ch, command)
		status := make([]byte, 4)
		binary.BigEndian.PutUint32(status, uint32(code))
		ch.SendRequest("exit-status", false, status)
		return
	}
}

func (s *Server) run(ch ssh.Channel, command string) int {
	cmd := exec.Command("/bin/sh", "-c", command)
	cmd.Env = append(os.Environ(), s.Env...)
	cmd.Stdout = ch
	cmd.Stderr = ch.Stderr()
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return 1
	}
	if err := cmd.Start(); err != nil {
		fmt.Fprintln(ch.Stderr(), err)
		return 127
	}
	go func() {
		io.Copy(stdin, ch)
		stdin.Close()
	}()
	if err := cmd.Wait(); err != nil {
		if exit, ok := err.(*exec.ExitError); ok {
			return exit.ExitCode()
		}
		return 1
	}
	return 0
}

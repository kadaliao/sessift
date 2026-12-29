// Package app is the app's state apart from its interface: the machines it
// searches, its key, and putting together what the machines answer.
package app

import (
	"encoding/json"
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"strings"

	"github.com/kadaliao/sessift/mobile/internal/remote"
)

// Config is what the app keeps between runs, but the private key.
type Config struct {
	Machines []remote.Machine `json:"machines"`
	// HostKeys are the machines' host keys, by host:port, in the form of a
	// line of authorized_keys.
	HostKeys map[string]string `json:"host_keys,omitempty"`
}

const configFile = "sessift.json"

// LoadConfig reads the config in dir; none there is an empty one.
func LoadConfig(dir string) (Config, error) {
	var c Config
	data, err := os.ReadFile(filepath.Join(dir, configFile))
	if errors.Is(err, fs.ErrNotExist) {
		return c, nil
	}
	if err != nil {
		return c, err
	}
	err = json.Unmarshal(data, &c)
	return c, err
}

// Save writes the config to dir, whole or not at all.
func (c Config) Save(dir string) error {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	data, err := json.MarshalIndent(c, "", "  ")
	if err != nil {
		return err
	}
	tmp, err := os.CreateTemp(dir, configFile+".*")
	if err != nil {
		return err
	}
	if _, err := tmp.Write(data); err != nil {
		tmp.Close()
		os.Remove(tmp.Name())
		return err
	}
	if err := tmp.Close(); err != nil {
		os.Remove(tmp.Name())
		return err
	}
	return os.Rename(tmp.Name(), filepath.Join(dir, configFile))
}

// Machine is the machine named name.
func (c Config) Machine(name string) (remote.Machine, bool) {
	for _, m := range c.Machines {
		if m.Name == name {
			return m, true
		}
	}
	return remote.Machine{}, false
}

// CheckMachine says what is wrong with m, to be saved in place of the
// machine named old ("" for a new one), or "" when nothing is.
func (c Config) CheckMachine(old string, m remote.Machine) string {
	switch {
	case strings.TrimSpace(m.Name) == "":
		return "给这台机器起个名字"
	case strings.ContainsAny(m.Name, "/\\"):
		return "名字里不能有斜杠"
	case strings.TrimSpace(m.Host) == "":
		return "填上主机名或 IP 地址"
	case strings.TrimSpace(m.User) == "":
		return "填上登录用的用户名"
	case m.Port < 0 || m.Port > 65535:
		return "端口要在 1 到 65535 之间"
	}
	if m.Name != old {
		if _, taken := c.Machine(m.Name); taken {
			return "已经有叫这个名字的机器了"
		}
	}
	return ""
}

// PutMachine saves m in place of the machine named old, or adds it.
func (c *Config) PutMachine(old string, m remote.Machine) {
	m.Name = strings.TrimSpace(m.Name)
	m.Host = strings.TrimSpace(m.Host)
	m.User = strings.TrimSpace(m.User)
	m.Command = strings.TrimSpace(m.Command)
	for i, have := range c.Machines {
		if have.Name == old {
			c.Machines[i] = m
			return
		}
	}
	c.Machines = append(c.Machines, m)
}

// RemoveMachine forgets the machine named name.
func (c *Config) RemoveMachine(name string) {
	for i, m := range c.Machines {
		if m.Name == name {
			c.Machines = append(c.Machines[:i:i], c.Machines[i+1:]...)
			return
		}
	}
}

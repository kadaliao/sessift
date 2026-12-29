// Sessift on phones: the sessions of AI coding agents on your computers,
// searched and read over SSH.
package main

import (
	"errors"
	"log"
	"os"
	"path/filepath"

	"github.com/egoist/mygo"
	// Lets tests drive the app from outside; release builds leave it out.
	_ "github.com/egoist/mygo/plugins/automation"
	"github.com/egoist/mygo/ui"

	"github.com/kadaliao/sessift/mobile/internal/app"
	"github.com/kadaliao/sessift/mobile/internal/remote"
	"github.com/kadaliao/sessift/mobile/internal/view"
)

const version = "0.1.0"

// keyName is where the private key is kept in the system's credential
// store.
const keyName = "ssh-key"

func main() {
	mygo.App.SetLanguages("zh-Hans")
	mygo.App.WhenReady(func() {
		dir, err := mygo.App.Path(mygo.PathUserData)
		if err != nil {
			log.Fatal(err)
		}
		cfg, err := app.LoadConfig(dir)
		if err != nil {
			log.Printf("config: %v", err)
		}
		id, err := identity(dir)
		if err != nil {
			log.Fatal(err)
		}
		state := view.New(version, dir, cfg, id)
		mygo.App.OnQuit(state.Close)
		mygo.App.OnDidBecomeActive(state.Resume)
		mygo.NewWindow(mygo.WindowOptions{
			Title:   "Sessift",
			Width:   420,
			Height:  860,
			Content: ui.View(state.View),
		})
	})
	if err := mygo.App.Run(); err != nil {
		log.Fatal(err)
	}
}

// identity is the app's SSH key: from the system's credential store, made
// the first time. Where there is no store, it is a file only the app reads.
func identity(dir string) (*remote.Identity, error) {
	if data, err := mygo.Secrets.Get(keyName); err == nil {
		return remote.ParseIdentity(data)
	} else if !errors.Is(err, mygo.ErrSecretNotFound) {
		log.Printf("credential store: %v; keeping the key in a file", err)
		return fileIdentity(filepath.Join(dir, "id_ed25519"))
	}
	id, err := remote.NewIdentity("sessift-mobile")
	if err != nil {
		return nil, err
	}
	if err := mygo.Secrets.Set(keyName, id.PEM()); err != nil {
		log.Printf("credential store: %v; keeping the key in a file", err)
		return fileIdentity(filepath.Join(dir, "id_ed25519"))
	}
	return id, nil
}

func fileIdentity(path string) (*remote.Identity, error) {
	if data, err := os.ReadFile(path); err == nil {
		return remote.ParseIdentity(data)
	}
	id, err := remote.NewIdentity("sessift-mobile")
	if err != nil {
		return nil, err
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return nil, err
	}
	return id, os.WriteFile(path, id.PEM(), 0o600)
}

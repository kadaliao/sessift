// Devserver plays two machines with made-up sessions, for the app on a
// simulator or an emulator: SSH on 127.0.0.1 (2201 and 2202), taking any
// key, running sessift over the fixture backend. On Android, `adb reverse
// tcp:2201 tcp:2201` (and 2202) lets the emulator reach them.
//
//	go run ./cmd/devserver -sessift ../target/release/sessift
package main

import (
	"crypto/ed25519"
	"crypto/sha256"
	"flag"
	"fmt"
	"log"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"time"

	"github.com/kadaliao/sessift/mobile/internal/demo"
	"github.com/kadaliao/sessift/mobile/internal/remote/sshtest"
)

func main() {
	bin := flag.String("sessift", "", "the sessift to run (default: the one on the PATH)")
	port := flag.Int("port", 2201, "the first machine's port; the next one's is one more")
	verbose := flag.Bool("v", false, "log the connections")
	flag.Parse()

	path := *bin
	if path == "" {
		var err error
		if path, err = exec.LookPath("sessift"); err != nil {
			log.Fatal("no sessift on the PATH: pass -sessift")
		}
	}
	path, _ = filepath.Abs(path)
	dir, err := os.MkdirTemp("", "sessift-devserver-")
	if err != nil {
		log.Fatal(err)
	}
	defer os.RemoveAll(dir)

	fixtures := demo.Fixtures(time.Now())
	var logger *log.Logger
	if *verbose {
		logger = log.New(os.Stderr, "", log.LstdFlags)
	}
	for i, name := range demo.Machines {
		home := filepath.Join(dir, name)
		must(os.MkdirAll(filepath.Join(home, ".sessift", "bin"), 0o755))
		must(os.Symlink(path, filepath.Join(home, ".sessift", "bin", "sessift")))
		fixture := filepath.Join(home, "fixture.json")
		must(os.WriteFile(fixture, fixtures[name], 0o644))
		srv := &sshtest.Server{
			Env: []string{"HOME=" + home, "SESSIFT_HOME=" + filepath.Join(home, ".sessift"), "SESSIFT_FIXTURE=" + fixture},
			Log: logger,
			// The same key every run, so the app keeps trusting it.
			HostKey: hostKey(name),
		}
		addr := fmt.Sprintf("127.0.0.1:%d", *port+i)
		must(srv.Start(addr))
		defer srv.Close()
		fmt.Printf("%-9s ssh://demo@%s\n", name, addr)
	}
	fmt.Println("Ctrl-C to stop")
	stop := make(chan os.Signal, 1)
	signal.Notify(stop, os.Interrupt)
	<-stop
}

// hostKey is machine name's host key, the same every run.
func hostKey(name string) ed25519.PrivateKey {
	seed := sha256.Sum256([]byte("sessift-devserver " + name))
	return ed25519.NewKeyFromSeed(seed[:])
}

func must(err error) {
	if err != nil {
		log.Fatal(err)
	}
}

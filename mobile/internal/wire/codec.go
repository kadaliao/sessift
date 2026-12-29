package wire

import (
	"bufio"
	"bytes"
	"encoding/binary"
	"errors"
	"fmt"
	"io"

	"github.com/klauspost/compress/zstd"
)

// Magic is what every server writes before its first frame.
var Magic = []byte("\x00SESSIFT\x00")

const (
	// MaxFrame is the largest frame either side may send.
	MaxFrame = 32 << 20
	// MaxNoise is how much a remote shell may print before the magic.
	MaxNoise = 64 << 10
	// compressAbove is the body size from which a frame is worth compressing.
	compressAbove = 1024
	flagZstd      = 1
)

var (
	encoder, _ = zstd.NewWriter(nil, zstd.WithEncoderLevel(zstd.SpeedDefault), zstd.WithEncoderConcurrency(1))
	decoder, _ = zstd.NewReader(nil, zstd.WithDecoderMaxMemory(MaxFrame), zstd.WithDecoderConcurrency(1))
)

// writeFrame writes body as one frame, compressed when compress allows it
// and the result is smaller.
func writeFrame(w io.Writer, body []byte, compress bool) error {
	flags := byte(0)
	if compress && len(body) > compressAbove {
		if packed := encoder.EncodeAll(body, nil); len(packed) < len(body) {
			body, flags = packed, flagZstd
		}
	}
	if len(body)+1 > MaxFrame {
		return fmt.Errorf("frame of %d bytes is over the limit", len(body)+1)
	}
	buf := make([]byte, 5+len(body))
	binary.BigEndian.PutUint32(buf, uint32(len(body)+1))
	buf[4] = flags
	copy(buf[5:], body)
	_, err := w.Write(buf)
	return err
}

// readFrame reads one frame and returns its body, decompressed.
func readFrame(r io.Reader) ([]byte, error) {
	var head [5]byte
	if _, err := io.ReadFull(r, head[:]); err != nil {
		return nil, err
	}
	n := int(binary.BigEndian.Uint32(head[:4]))
	if n < 1 || n > MaxFrame {
		return nil, fmt.Errorf("frame length %d is out of range", n)
	}
	body := make([]byte, n-1)
	if _, err := io.ReadFull(r, body); err != nil {
		return nil, err
	}
	switch head[4] {
	case 0:
		return body, nil
	case flagZstd:
		out, err := decoder.DecodeAll(body, nil)
		if err != nil {
			return nil, fmt.Errorf("zstd: %w", err)
		}
		return out, nil
	default:
		return nil, fmt.Errorf("unknown frame flags %#x", head[4])
	}
}

// NoiseError is what skipMagic returns when the stream ends or overflows
// before the magic: Noise is what the remote printed instead, as a shell's
// "command not found".
type NoiseError struct {
	Noise []byte
	Err   error
}

func (e *NoiseError) Error() string {
	text := string(bytes.TrimSpace(e.Noise))
	if text == "" {
		return "the server sent nothing: " + e.Err.Error()
	}
	return text
}

func (e *NoiseError) Unwrap() error { return e.Err }

// errTooNoisy is the NoiseError's Err when more than MaxNoise came first.
var errTooNoisy = errors.New("too much output before the server started")

// skipMagic reads up to and including the magic, dropping what a login
// shell may print before it.
func skipMagic(r *bufio.Reader) error {
	var seen []byte
	for {
		b, err := r.ReadByte()
		if err != nil {
			return &NoiseError{Noise: seen, Err: err}
		}
		seen = append(seen, b)
		if bytes.HasSuffix(seen, Magic) {
			return nil
		}
		if len(seen) > MaxNoise+len(Magic) {
			return &NoiseError{Noise: seen[:MaxNoise], Err: errTooNoisy}
		}
	}
}

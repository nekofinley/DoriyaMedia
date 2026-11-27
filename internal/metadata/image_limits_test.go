package metadata

import (
	"bytes"
	"context"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"

	"doriyamedia/internal/config"
	"doriyamedia/internal/source"
)

var testPNGHeader = []byte{0x89, 'P', 'N', 'G', '\r', '\n', 0x1a, '\n'}

type repeatingReader struct{}

func (repeatingReader) Read(p []byte) (int, error) {
	for i := range p {
		p[i] = 0
	}
	return len(p), nil
}

func testPNGStream(size int) io.Reader {
	if size < len(testPNGHeader) {
		panic("test PNG stream is shorter than its header")
	}
	return io.MultiReader(
		bytes.NewReader(testPNGHeader),
		io.LimitReader(repeatingReader{}, int64(size-len(testPNGHeader))),
	)
}

type failingImageReader struct {
	readPrefix bool
}

func (r *failingImageReader) Read(p []byte) (int, error) {
	if !r.readPrefix {
		r.readPrefix = true
		return copy(p, testPNGHeader), nil
	}
	return 0, errors.New("forced image read failure")
}

type imageTestDriver struct {
	body    io.Reader
	openErr error
}

func (d imageTestDriver) List(context.Context, string) ([]source.Entry, error) {
	return nil, nil
}

func (d imageTestDriver) DirectURL(context.Context, string) (string, map[string]string, error) {
	return "", nil, nil
}

func (d imageTestDriver) Open(context.Context, string) (io.ReadCloser, error) {
	if d.openErr != nil {
		return nil, d.openErr
	}
	return io.NopCloser(d.body), nil
}

func (d imageTestDriver) ProbeURL(context.Context, string) (string, map[string]string, error) {
	return "", nil, nil
}

func (d imageTestDriver) HasDirect() bool {
	return false
}

func newImageTestManager(t *testing.T) *Manager {
	t.Helper()
	return NewManager(nil, &config.Config{DataDir: t.TempDir()})
}

func assertImageSaveResult(t *testing.T, m *Manager, name string, wantSaved bool, wantSize int64) {
	t.Helper()
	if !wantSaved {
		if name != "" {
			t.Fatalf("save returned %q, want rejection", name)
		}
		entries, err := os.ReadDir(m.Cfg.ImagesDir())
		if err != nil {
			if errors.Is(err, os.ErrNotExist) {
				return
			}
			t.Fatalf("read images directory: %v", err)
		}
		if len(entries) != 0 {
			t.Fatalf("rejected image left %d file(s) in the artwork directory", len(entries))
		}
		return
	}
	if name == "" {
		t.Fatal("save was rejected, want saved image")
	}
	info, err := os.Stat(filepath.Join(m.Cfg.ImagesDir(), name))
	if err != nil {
		t.Fatalf("stat saved image: %v", err)
	}
	if info.Size() != wantSize {
		t.Fatalf("saved image size = %d, want %d", info.Size(), wantSize)
	}
}

func TestSaveURLImageEnforcesLimit(t *testing.T) {
	tests := []struct {
		name      string
		size      int
		wantSaved bool
	}{
		{name: "exactly limit", size: maxArtworkImageBytes, wantSaved: true},
		{name: "over limit", size: maxArtworkImageBytes + 1, wantSaved: false},
		{name: "short response", size: 99, wantSaved: false},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			body := testPNGStream(tc.size)
			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
				w.WriteHeader(http.StatusOK)
				_, _ = io.Copy(w, body)
			}))
			defer server.Close()

			m := newImageTestManager(t)
			name := m.saveURLImage(context.Background(), server.URL+"/poster.png", 1, "poster")
			assertImageSaveResult(t, m, name, tc.wantSaved, int64(tc.size))
		})
	}
}

func TestSaveRawImageEnforcesLimit(t *testing.T) {
	tests := []struct {
		name      string
		body      io.Reader
		openErr   error
		wantSaved bool
	}{
		{name: "exactly limit", body: testPNGStream(maxArtworkImageBytes), wantSaved: true},
		{name: "over limit", body: testPNGStream(maxArtworkImageBytes + 1), wantSaved: false},
		{name: "read error", body: &failingImageReader{}, wantSaved: false},
		{name: "short response", body: testPNGStream(99), wantSaved: false},
		{name: "open error", openErr: errors.New("forced image open failure"), wantSaved: false},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			m := newImageTestManager(t)
			drv := imageTestDriver{body: tc.body, openErr: tc.openErr}
			name := m.saveRawImage(context.Background(), drv, "/poster.png", 2, "poster")

			wantSize := int64(0)
			if tc.wantSaved {
				wantSize = maxArtworkImageBytes
			}
			assertImageSaveResult(t, m, name, tc.wantSaved, wantSize)
		})
	}
}

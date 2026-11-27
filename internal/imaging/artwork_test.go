package imaging

import "testing"

func TestArtworkContentTypeAndExtension(t *testing.T) {
	cases := []struct {
		name  string
		data  []byte
		media string
		ext   string
	}{
		{
			name: "png", media: "image/png", ext: ".png",
			data: []byte("\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"),
		},
		{
			name: "jpeg", media: "image/jpeg", ext: ".jpg",
			data: []byte{0xff, 0xd8, 0xff, 0xe0},
		},
		{
			name: "gif87", media: "image/gif", ext: ".gif",
			data: []byte("GIF87a"),
		},
		{
			name: "gif89", media: "image/gif", ext: ".gif",
			data: []byte("GIF89a"),
		},
		{
			name: "webp", media: "image/webp", ext: ".webp",
			data: []byte("RIFF\x10\x00\x00\x00WEBPVP8 "),
		},
		{
			name: "avif major brand", media: "image/avif", ext: ".avif",
			data: avifFixture("avif", nil),
		},
		{
			name: "avif compatible brand", media: "image/avif", ext: ".avif",
			data: avifFixture("mif1", []string{"miaf", "avif"}),
		},
		{
			name: "avis sequence", media: "image/avif", ext: ".avif",
			data: avifFixture("avis", nil),
		},
		{
			name: "svg rejected", data: []byte("<svg></svg>"),
		},
		{
			name: "html rejected", data: []byte("<html></html>"),
		},
		{
			name: "heic rejected", data: avifFixture("heic", []string{"heic", "mif1"}),
		},
		{
			name: "mp4 rejected", data: avifFixture("isom", []string{"isom", "mp41"}),
		},
		{
			name: "truncated ftyp rejected", data: []byte("\x00\x00\x00\x20ftypavif"),
		},
		{
			name: "ftyp size beyond data rejected", data: []byte("\x00\x00\x00\x40ftypavif\x00\x00\x00\x00mif1miaf"),
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if got := ArtworkContentType(tc.data); got != tc.media {
				t.Fatalf("ArtworkContentType = %q, want %q", got, tc.media)
			}
			if got := ArtworkExtension(tc.data); got != tc.ext {
				t.Fatalf("ArtworkExtension = %q, want %q", got, tc.ext)
			}
		})
	}
}

func avifFixture(major string, compatible []string) []byte {
	size := 16 + 4*len(compatible)
	data := make([]byte, size)
	data[0] = byte(size >> 24)
	data[1] = byte(size >> 16)
	data[2] = byte(size >> 8)
	data[3] = byte(size)
	copy(data[4:8], "ftyp")
	copy(data[8:12], major)
	for i, brand := range compatible {
		copy(data[16+i*4:20+i*4], brand)
	}
	return data
}

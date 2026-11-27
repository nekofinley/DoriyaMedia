package imaging

import (
	"bytes"
	"testing"
)

func TestArtworkContentTypeAVIFCompatibleBrandBeyondLegacySniffWindow(t *testing.T) {
	// AVIF still images commonly use mif1 as the major brand and carry avif
	// later in the compatible-brand list. Keep enough real ISO BMFF brands
	// ahead of it to prove detection does not stop at a 64-byte prefix.
	compatible := []string{
		"mif1", "miaf", "MA1B", "MA1A", "MiHA", "MiHB",
		"isom", "iso2", "mp41", "mp42", "M4V ", "M4A ",
		"dash", "msdh", "msix", "cmfc", "cmf2",
		"avif",
	}
	data := avifFixture("mif1", compatible)
	if len(data) <= 64 {
		t.Fatalf("fixture is only %d bytes; it must exercise a longer ftyp box", len(data))
	}
	if brandOffset := bytes.Index(data, []byte("avif")); brandOffset < 64 {
		t.Fatalf("avif brand offset = %d, want >= 64", brandOffset)
	}

	if got := ArtworkContentType(data); got != "image/avif" {
		t.Fatalf("ArtworkContentType = %q, want image/avif", got)
	}
	if got := ArtworkExtension(data); got != ".avif" {
		t.Fatalf("ArtworkExtension = %q, want .avif", got)
	}
}

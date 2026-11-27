package imaging

// ArtworkContentType identifies the raster image formats accepted by native
// clients. It deliberately does not return image/svg+xml: SVG is active content
// and must never be served as ordinary cached artwork.
func ArtworkContentType(data []byte) string {
	switch {
	case hasPrefix(data, []byte("\x89PNG\r\n\x1a\n")):
		return "image/png"
	case len(data) >= 3 && data[0] == 0xff && data[1] == 0xd8 && data[2] == 0xff:
		return "image/jpeg"
	case hasPrefix(data, []byte("GIF87a")), hasPrefix(data, []byte("GIF89a")):
		return "image/gif"
	case len(data) >= 12 && string(data[:4]) == "RIFF" && string(data[8:12]) == "WEBP":
		return "image/webp"
	case isAVIF(data):
		return "image/avif"
	default:
		return ""
	}
}

// ArtworkExtension returns the canonical cache-file suffix for a supported
// image. An empty result means the bytes are not acceptable artwork.
func ArtworkExtension(data []byte) string {
	switch ArtworkContentType(data) {
	case "image/png":
		return ".png"
	case "image/jpeg":
		return ".jpg"
	case "image/gif":
		return ".gif"
	case "image/webp":
		return ".webp"
	case "image/avif":
		return ".avif"
	default:
		return ""
	}
}

func hasPrefix(data, prefix []byte) bool {
	if len(data) < len(prefix) {
		return false
	}
	for i := range prefix {
		if data[i] != prefix[i] {
			return false
		}
	}
	return true
}

// isAVIF checks the ftyp box and its compatible brands. Matching only "ftyp"
// would also accept HEIC, MP4, and other ISO media containers.
func isAVIF(data []byte) bool {
	if len(data) < 16 || string(data[4:8]) != "ftyp" {
		return false
	}
	boxSize := int64(binaryBigEndian32(data[:4]))
	if boxSize < 16 || boxSize > int64(len(data)) {
		return false
	}
	if majorBrand(data[8:12]) {
		return true
	}
	for offset := 16; offset+4 <= int(boxSize); offset += 4 {
		if majorBrand(data[offset : offset+4]) {
			return true
		}
	}
	return false
}

func majorBrand(brand []byte) bool {
	return string(brand) == "avif" || string(brand) == "avis"
}

func binaryBigEndian32(data []byte) uint32 {
	return uint32(data[0])<<24 | uint32(data[1])<<16 | uint32(data[2])<<8 | uint32(data[3])
}

package db

import (
	"path/filepath"
	"sort"
	"testing"

	"doriyamedia/internal/models"
)

// ItemsByLibrary is shared by the legacy library page and the v1 client API.
// The v1 contract is a literal, case-sensitive contains search: SQL LIKE's
// ASCII case folding and wildcard handling must not leak into it.
func TestItemsByLibrarySearchIsLiteralCaseSensitiveContains(t *testing.T) {
	store, err := Open(filepath.Join(t.TempDir(), "library-search.db"))
	if err != nil {
		t.Fatalf("open: %v", err)
	}
	defer store.DB.Close()

	src := &models.Source{Name: "local", Type: "local", Config: "{}"}
	if err := store.CreateSource(src); err != nil {
		t.Fatalf("create source: %v", err)
	}
	lib := &models.Library{Name: "Movies", Type: "movie", SourceID: src.ID, Path: "/", Providers: "[]"}
	if err := store.CreateLibrary(lib); err != nil {
		t.Fatalf("create library: %v", err)
	}

	names := []string{
		"Alpha",
		"alpha",
		"ALPHA",
		"100% Pure",
		"100X Pure",
		"under_score",
		"underXscore",
		`C:\Media\Show`,
		"C:/Media/Show",
		"中文标题",
		"标题中文",
		"",
	}
	for _, name := range names {
		if err := store.InsertItem(&models.Item{LibraryID: lib.ID, Type: "movie", Name: name}); err != nil {
			t.Fatalf("insert %q: %v", name, err)
		}
	}

	cases := []struct {
		name   string
		search string
		want   []string
	}{
		{name: "uppercase is case sensitive", search: "A", want: []string{"Alpha", "ALPHA"}},
		{name: "lowercase is case sensitive", search: "a", want: []string{"Alpha", "alpha", `C:\Media\Show`, "C:/Media/Show"}},
		{name: "percent is literal", search: "%", want: []string{"100% Pure"}},
		{name: "underscore is literal", search: "_", want: []string{"under_score"}},
		{name: "backslash is literal", search: `\`, want: []string{`C:\Media\Show`}},
		{name: "Chinese substring", search: "文标", want: []string{"中文标题"}},
		{name: "Chinese prefix", search: "标题中", want: []string{"标题中文"}},
		{name: "no match", search: "missing", want: nil},
		{name: "empty search returns all", search: "", want: names},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			items, total, err := store.ItemsByLibrary(lib.ID, "", tc.search, "name", false, 0, 100)
			if err != nil {
				t.Fatalf("search: %v", err)
			}
			if total != len(tc.want) {
				t.Fatalf("total = %d, want %d", total, len(tc.want))
			}
			got := make([]string, 0, len(items))
			for _, item := range items {
				got = append(got, item.Name)
			}
			sort.Strings(got)
			want := append([]string(nil), tc.want...)
			sort.Strings(want)
			if len(got) != len(want) {
				t.Fatalf("items = %q, want %q", got, want)
			}
			for i := range got {
				if got[i] != want[i] {
					t.Fatalf("items = %q, want %q", got, want)
				}
			}
		})
	}
}

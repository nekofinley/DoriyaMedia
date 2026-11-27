package api

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"doriyamedia/internal/models"
)

type v1LibraryFixture struct {
	movieLibraryID  int64
	seriesLibraryID int64
	hiddenLibraryID int64
	movieID         int64
	movieFileID     int64
	hiddenItemID    int64
	hiddenFileID    int64
	showID          int64
	seasonID        int64
	episodeID       int64
	episodeFileID   int64
	privateValues   []string
}

func seedV1LibraryFixture(t *testing.T, srv *Server) v1LibraryFixture {
	t.Helper()

	const (
		sourceURL          = "https://source.example.invalid/private"
		sourceConfigCanary = "SOURCE_CONFIG_CANARY"
		sourceURLValue     = sourceURL + "?token=SOURCE_URL_QUERY_CANARY"
		sourceUserCanary   = "SOURCE_USER_CANARY"
		sourcePassCanary   = "SOURCE_PASSWORD_CANARY"
		libraryPathCanary  = "LIBRARY_PATH_CANARY"
		mediaPathCanary    = "MEDIA_PATH_CANARY"
		mediaQueryCanary   = "MEDIA_QUERY_CANARY"
		subtitlePathCanary = "SUBTITLE_PATH_CANARY"
		hiddenBrowseCanary = "HIDDEN_BROWSE_CANARY"
		probeJSON          = `{"format":{"format_name":"matroska,webm","duration":"120.0","bit_rate":"1000"},"streams":[{"index":0,"codec_type":"video","codec_name":"h264","width":1920,"height":1080},{"index":1,"codec_type":"audio","codec_name":"aac","channels":2,"tags":{"language":"jpn"}}]}`
	)

	src := &models.Source{
		Name: "Private Source",
		Type: "webdav",
		Config: fmt.Sprintf(
			`{"webdav_url":"%s","webdav_user":"%s","webdav_pass":"%s","marker":"%s"}`,
			sourceURLValue, sourceUserCanary, sourcePassCanary, sourceConfigCanary,
		),
	}
	if err := srv.Store.CreateSource(src); err != nil {
		t.Fatalf("create source: %v", err)
	}

	movieLibrary := &models.Library{
		Name: "Fixture Movies", Type: "movie", SourceID: src.ID,
		Path: "/" + libraryPathCanary, Providers: `["nfo"]`,
	}
	if err := srv.Store.CreateLibrary(movieLibrary); err != nil {
		t.Fatalf("create movie library: %v", err)
	}
	seriesLibrary := &models.Library{
		Name: "Fixture Series", Type: "series", SourceID: src.ID,
		Path: "/" + libraryPathCanary + "/series", Providers: `["nfo"]`,
	}
	if err := srv.Store.CreateLibrary(seriesLibrary); err != nil {
		t.Fatalf("create series library: %v", err)
	}
	hiddenLibrary := &models.Library{
		Name: "__browse__-v1-library-test", Type: "movie", SourceID: src.ID,
		Path: "/hidden", Providers: `[]`,
	}
	if err := srv.Store.CreateLibrary(hiddenLibrary); err != nil {
		t.Fatalf("create hidden library: %v", err)
	}

	movie := &models.Item{
		LibraryID: movieLibrary.ID, Type: "movie", Name: "Fixture Movie",
		OriginalTitle: "Fixture Movie Original", Year: 2026, TMDBID: 12345,
		Overview: "A safe overview.", PosterPath: "poster-safe.jpg",
		BackdropPath: "backdrop-safe.jpg", Rating: 8.4, Genres: `["Drama"]`,
		SourceType: "webdav",
	}
	if err := srv.Store.InsertItem(movie); err != nil {
		t.Fatalf("insert movie: %v", err)
	}

	show := &models.Item{
		LibraryID: seriesLibrary.ID, Type: "show", Name: "Fixture Show",
		OriginalTitle: "Fixture Show Original", Year: 2025, TMDBID: 23456,
		Overview: "A safe show overview.", PosterPath: "show-poster-safe.jpg",
		Rating: 7.9, Genres: `["Mystery"]`, SourceType: "webdav",
	}
	if err := srv.Store.InsertItem(show); err != nil {
		t.Fatalf("insert show: %v", err)
	}
	showID := show.ID
	season := &models.Item{
		LibraryID: seriesLibrary.ID, Type: "season", ParentID: &showID,
		Name: "Season 1", Season: 1, SourceType: "webdav",
	}
	if err := srv.Store.InsertItem(season); err != nil {
		t.Fatalf("insert season: %v", err)
	}
	seasonID := season.ID
	episode := &models.Item{
		LibraryID: seriesLibrary.ID, Type: "episode", ParentID: &seasonID,
		Name: "Episode 1", Season: 1, Episode: 1, StillPath: "still-safe.jpg",
		SourceType: "webdav",
	}
	if err := srv.Store.InsertItem(episode); err != nil {
		t.Fatalf("insert episode: %v", err)
	}
	hiddenItem := &models.Item{
		LibraryID: hiddenLibrary.ID, Type: "movie",
		Name: "Hidden Scratchpad " + hiddenBrowseCanary, SourceType: "webdav",
	}
	if err := srv.Store.InsertItem(hiddenItem); err != nil {
		t.Fatalf("insert hidden item: %v", err)
	}

	movieFileID, err := srv.Store.UpsertFile(&models.MediaFile{
		ItemID: movie.ID, SourceID: src.ID,
		Path: "https://source.example.invalid/" + mediaPathCanary + "-rip" +
			"/movie.mkv?signature=" + mediaQueryCanary,
		Size: 123456, MTime: 1700000000, Probe: probeJSON,
	})
	if err != nil {
		t.Fatalf("upsert movie file: %v", err)
	}
	if err := srv.Store.UpsertSubtitle(&models.Subtitle{
		FileID: movieFileID, Path: "/" + subtitlePathCanary + "/english.ass",
		Lang: "en", Title: "English", Format: "ass", Convertible: true,
	}); err != nil {
		t.Fatalf("upsert subtitle: %v", err)
	}

	episodeFileID, err := srv.Store.UpsertFile(&models.MediaFile{
		ItemID: episode.ID, SourceID: src.ID,
		Path: "https://source.example.invalid/" + mediaPathCanary + "-rip" +
			"/episode-01.mkv?signature=" + mediaQueryCanary,
		Size: 654321, MTime: 1700000001, Probe: probeJSON,
	})
	if err != nil {
		t.Fatalf("upsert episode file: %v", err)
	}
	hiddenFileID, err := srv.Store.UpsertFile(&models.MediaFile{
		ItemID: hiddenItem.ID, SourceID: src.ID,
		Path: "/hidden/" + hiddenBrowseCanary + ".mkv",
		Size: 42, MTime: 1700000002, Probe: probeJSON,
	})
	if err != nil {
		t.Fatalf("upsert hidden file: %v", err)
	}

	return v1LibraryFixture{
		movieLibraryID:  movieLibrary.ID,
		seriesLibraryID: seriesLibrary.ID,
		hiddenLibraryID: hiddenLibrary.ID,
		movieID:         movie.ID,
		movieFileID:     movieFileID,
		hiddenItemID:    hiddenItem.ID,
		hiddenFileID:    hiddenFileID,
		showID:          show.ID,
		seasonID:        season.ID,
		episodeID:       episode.ID,
		episodeFileID:   episodeFileID,
		privateValues: []string{
			sourceConfigCanary, sourceURLValue, sourceUserCanary, sourcePassCanary,
			libraryPathCanary, mediaPathCanary, mediaQueryCanary, subtitlePathCanary,
			hiddenBrowseCanary,
		},
	}
}

func v1NewTestDevice(t *testing.T, base string, web *http.Client, name string) (map[string]string, string) {
	t.Helper()
	_, token := v1IssueDevice(t, base, web, name)
	accessToken := v1StringField(t, token, "access_token")
	return map[string]string{"Authorization": "Bearer " + accessToken}, accessToken
}

func v1ArrayCall(t *testing.T, client *http.Client, endpoint string, headers map[string]string) (int, http.Header, []any, []byte) {
	t.Helper()
	req, err := http.NewRequest(http.MethodGet, endpoint, nil)
	if err != nil {
		t.Fatalf("new request: %v", err)
	}
	for key, value := range headers {
		req.Header.Set(key, value)
	}
	resp, err := client.Do(req)
	if err != nil {
		t.Fatalf("GET %s: %v", endpoint, err)
	}
	defer resp.Body.Close()
	raw, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatalf("read response: %v", err)
	}
	var out []any
	if len(bytes.TrimSpace(raw)) > 0 {
		if err := json.Unmarshal(raw, &out); err != nil {
			t.Fatalf("decode array response for %s: %v; body %q", endpoint, err, raw)
		}
	}
	return resp.StatusCode, resp.Header.Clone(), out, raw
}

func v1RawCall(t *testing.T, client *http.Client, method, endpoint string, headers map[string]string) (int, http.Header, []byte) {
	t.Helper()
	req, err := http.NewRequest(method, endpoint, nil)
	if err != nil {
		t.Fatalf("new request: %v", err)
	}
	for key, value := range headers {
		req.Header.Set(key, value)
	}
	resp, err := client.Do(req)
	if err != nil {
		t.Fatalf("%s %s: %v", method, endpoint, err)
	}
	defer resp.Body.Close()
	raw, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatalf("read response: %v", err)
	}
	return resp.StatusCode, resp.Header.Clone(), raw
}

func v1IntField(t *testing.T, body map[string]any, key string) int64 {
	t.Helper()
	value, ok := body[key].(float64)
	if !ok || value < 0 {
		t.Fatalf("field %q is not a non-negative number: %v", key, body)
	}
	return int64(value)
}

func v1ArrayField(t *testing.T, body map[string]any, key string) []any {
	t.Helper()
	value, ok := body[key].([]any)
	if !ok {
		t.Fatalf("field %q is not an array: %v", key, body)
	}
	return value
}

func v1AssertNoForbiddenJSONKeys(t *testing.T, value any, forbidden map[string]struct{}) {
	t.Helper()
	switch typed := value.(type) {
	case map[string]any:
		for key, child := range typed {
			if _, blocked := forbidden[key]; blocked {
				t.Fatalf("response contains forbidden field %q in %v", key, typed)
			}
			v1AssertNoForbiddenJSONKeys(t, child, forbidden)
		}
	case []any:
		for _, child := range typed {
			v1AssertNoForbiddenJSONKeys(t, child, forbidden)
		}
	}
}

func v1AssertBodyExcludes(t *testing.T, body []byte, values ...string) {
	t.Helper()
	for _, value := range values {
		if value != "" && bytes.Contains(body, []byte(value)) {
			t.Fatalf("response body leaked private value %q: %s", value, body)
		}
	}
}

func TestV1LibraryDeviceBearerResponseShapesAndLeakage(t *testing.T) {
	srv, ts := newDeviceAuthServer(t)
	fixture := seedV1LibraryFixture(t, srv)
	adminWeb, webToken := v1SetupAdmin(t, ts.URL)
	headers, accessToken := v1NewTestDevice(t, ts.URL, adminWeb, "Library Shape Device")
	privateValues := append(append([]string{}, fixture.privateValues...), webToken, accessToken)

	me := v1Call(t, adminWeb, http.MethodGet, ts.URL+"/api/v1/me", nil, headers)
	if me.Status != http.StatusOK {
		t.Fatalf("me status = %d; body %s", me.Status, me.Body)
	}
	if me.Header.Get("Cache-Control") != "no-store" {
		t.Fatalf("me Cache-Control = %q", me.Header.Get("Cache-Control"))
	}
	v1AssertKeys(t, me.JSON, []string{"user"})
	user := v1ObjectField(t, me.JSON, "user")
	v1AssertKeys(t, user, []string{"id", "name", "role"})
	if user["name"] != "admin" || user["role"] != models.RoleAdmin {
		t.Fatalf("unexpected me identity: %v", user)
	}

	libStatus, libHeader, libs, libBody := v1ArrayCall(t, adminWeb, ts.URL+"/api/v1/libraries", headers)
	if libStatus != http.StatusOK {
		t.Fatalf("libraries status = %d; body %s", libStatus, libBody)
	}
	if libHeader.Get("Cache-Control") != "no-store" {
		t.Fatalf("libraries Cache-Control = %q", libHeader.Get("Cache-Control"))
	}
	if len(libs) != 2 {
		t.Fatalf("visible libraries = %d, want 2; body %s", len(libs), libBody)
	}
	for _, raw := range libs {
		library, ok := raw.(map[string]any)
		if !ok {
			t.Fatalf("library entry is not an object: %v", raw)
		}
		v1AssertKeys(t, library, []string{"id", "name", "type", "created_at"})
	}

	home := v1Call(t, adminWeb, http.MethodGet, ts.URL+"/api/v1/home", nil, headers)
	if home.Status != http.StatusOK {
		t.Fatalf("home status = %d; body %s", home.Status, home.Body)
	}
	v1AssertKeys(t, home.JSON, []string{
		"continue_watching", "recent_movies", "recent_shows",
		"movie_total", "show_total", "libraries",
	})
	if got := len(v1ArrayField(t, home.JSON, "continue_watching")); got != 0 {
		t.Fatalf("continue_watching length = %d, want empty array", got)
	}
	if got := len(v1ArrayField(t, home.JSON, "recent_movies")); got != 1 {
		t.Fatalf("recent_movies length = %d, want 1", got)
	}
	if got := len(v1ArrayField(t, home.JSON, "recent_shows")); got != 1 {
		t.Fatalf("recent_shows length = %d, want 1", got)
	}
	if v1IntField(t, home.JSON, "movie_total") != 1 || v1IntField(t, home.JSON, "show_total") != 1 {
		t.Fatalf("unexpected home totals: %v", home.JSON)
	}

	itemsURL := fmt.Sprintf(
		"%s/api/v1/items?library_id=%d&type=movie&search=Fixture&sort=name&roots=true&offset=0&limit=10",
		ts.URL, fixture.movieLibraryID,
	)
	items := v1Call(t, adminWeb, http.MethodGet, itemsURL, nil, headers)
	if items.Status != http.StatusOK {
		t.Fatalf("items status = %d; body %s", items.Status, items.Body)
	}
	v1AssertKeys(t, items.JSON, []string{"items", "total"})
	itemList := v1ArrayField(t, items.JSON, "items")
	if len(itemList) != 1 || v1IntField(t, items.JSON, "total") != 1 {
		t.Fatalf("unexpected items page: %v", items.JSON)
	}
	item := itemList[0].(map[string]any)
	if v1IntField(t, item, "id") != fixture.movieID {
		t.Fatalf("unexpected movie item: %v", item)
	}

	movieDetail := v1Call(t, adminWeb, http.MethodGet,
		fmt.Sprintf("%s/api/v1/items/%d", ts.URL, fixture.movieID), nil, headers)
	if movieDetail.Status != http.StatusOK {
		t.Fatalf("movie detail status = %d; body %s", movieDetail.Status, movieDetail.Body)
	}
	v1AssertKeys(t, movieDetail.JSON, []string{"item", "library", "files"})
	files := v1ArrayField(t, movieDetail.JSON, "files")
	if len(files) != 1 {
		t.Fatalf("movie files length = %d, want 1", len(files))
	}
	file := files[0].(map[string]any)
	v1AssertKeys(t, file, []string{"id", "size", "mtime", "label", "media", "subtitles"})
	if file["path"] != nil || file["source_id"] != nil || file["probe"] != nil {
		t.Fatalf("movie file leaked storage fields: %v", file)
	}
	subtitles := v1ArrayField(t, file, "subtitles")
	if len(subtitles) != 1 {
		t.Fatalf("subtitle count = %d, want 1", len(subtitles))
	}
	subtitle := subtitles[0].(map[string]any)
	if _, leaked := subtitle["path"]; leaked {
		t.Fatalf("subtitle leaked path: %v", subtitle)
	}
	v1AssertKeys(t, subtitle, []string{
		"id", "file_id", "lang", "title", "format", "embedded", "convertible",
	})

	showDetail := v1Call(t, adminWeb, http.MethodGet,
		fmt.Sprintf("%s/api/v1/items/%d", ts.URL, fixture.showID), nil, headers)
	if showDetail.Status != http.StatusOK {
		t.Fatalf("show detail status = %d; body %s", showDetail.Status, showDetail.Body)
	}
	v1AssertKeys(t, showDetail.JSON, []string{"item", "library", "seasons"})
	seasons := v1ArrayField(t, showDetail.JSON, "seasons")
	if len(seasons) != 1 {
		t.Fatalf("season count = %d, want 1", len(seasons))
	}
	season := seasons[0].(map[string]any)
	if _, nested := season["item"]; nested {
		t.Fatalf("season must use the flattened WebUI shape: %v", season)
	}
	if v1IntField(t, season, "id") != fixture.seasonID {
		t.Fatalf("unexpected season: %v", season)
	}
	if got := len(v1ArrayField(t, season, "episodes")); got != 1 {
		t.Fatalf("show season episode count = %d, want 1", got)
	}

	seasonDetail := v1Call(t, adminWeb, http.MethodGet,
		fmt.Sprintf("%s/api/v1/items/%d", ts.URL, fixture.seasonID), nil, headers)
	if seasonDetail.Status != http.StatusOK {
		t.Fatalf("season detail status = %d; body %s", seasonDetail.Status, seasonDetail.Body)
	}
	v1AssertKeys(t, seasonDetail.JSON, []string{"item", "library", "episodes", "show"})
	episodes := v1ArrayField(t, seasonDetail.JSON, "episodes")
	if len(episodes) != 1 {
		t.Fatalf("episode count = %d, want 1", len(episodes))
	}
	episode := episodes[0].(map[string]any)
	if _, nested := episode["item"]; nested {
		t.Fatalf("episode must use the flattened WebUI shape: %v", episode)
	}
	if v1IntField(t, episode, "id") != fixture.episodeID ||
		v1IntField(t, episode, "file_id") != fixture.episodeFileID {
		t.Fatalf("unexpected episode: %v", episode)
	}
	versions := v1ArrayField(t, episode, "versions")
	if len(versions) != 1 {
		t.Fatalf("episode version count = %d, want 1", len(versions))
	}
	version := versions[0].(map[string]any)
	if current, _ := version["current"].(bool); !current ||
		v1IntField(t, version, "id") != v1IntField(t, episode, "file_id") {
		t.Fatalf("episode file_id must identify its current version: %v", episode)
	}

	progressStatus, _, progressList, progressBody := v1ArrayCall(
		t, adminWeb, ts.URL+"/api/v1/progress", headers,
	)
	if progressStatus != http.StatusOK || len(progressList) != 0 {
		t.Fatalf("initial progress list status/body = %d %s", progressStatus, progressBody)
	}

	allBodies := [][]byte{
		me.Body, libBody, home.Body, items.Body, movieDetail.Body,
		showDetail.Body, seasonDetail.Body, progressBody,
	}
	allJSON := []any{
		me.JSON, libs, home.JSON, items.JSON, movieDetail.JSON,
		showDetail.JSON, seasonDetail.JSON, progressList,
	}
	forbidden := map[string]struct{}{
		"access_token": {}, "authorization": {}, "base_url": {}, "bili_cookie": {},
		"config": {}, "cookie": {}, "headers": {}, "pass_hash": {},
		"path": {}, "probe": {}, "refresh_token": {}, "salt": {}, "source_id": {},
		"sources": {}, "token": {}, "url": {}, "user_id": {},
		"webdav_pass": {}, "webdav_url": {}, "webdav_user": {},
	}
	for _, body := range allBodies {
		v1AssertBodyExcludes(t, body, privateValues...)
	}
	for _, value := range allJSON {
		v1AssertNoForbiddenJSONKeys(t, value, forbidden)
	}

	cookieOnly := []struct {
		method string
		path   string
		body   any
	}{
		{http.MethodGet, "/api/v1/me", nil},
		{http.MethodGet, "/api/v1/libraries", nil},
		{http.MethodGet, "/api/v1/home", nil},
		{http.MethodGet, fmt.Sprintf("/api/v1/items?library_id=%d", fixture.movieLibraryID), nil},
		{http.MethodGet, fmt.Sprintf("/api/v1/items/%d", fixture.movieID), nil},
		{http.MethodGet, "/api/v1/progress", nil},
		{http.MethodPut, fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), map[string]any{
			"position": 10, "duration": 100,
		}},
	}
	for _, tc := range cookieOnly {
		resp := v1Call(t, adminWeb, tc.method, ts.URL+tc.path, tc.body, nil)
		v1AssertError(t, resp, http.StatusUnauthorized, V1ErrorUnauthenticated)
		v1AssertBodyExcludes(t, resp.Body, privateValues...)
	}
}

func TestV1LibraryItemsParameterBoundaries(t *testing.T) {
	srv, ts := newDeviceAuthServer(t)
	fixture := seedV1LibraryFixture(t, srv)
	adminWeb, _ := v1SetupAdmin(t, ts.URL)
	headers, _ := v1NewTestDevice(t, ts.URL, adminWeb, "Parameter Device")

	movieLibrary := fmt.Sprintf("%d", fixture.movieLibraryID)
	cases := []struct {
		name string
		path string
	}{
		{"missing library", "/api/v1/items"},
		{"empty library", "/api/v1/items?library_id="},
		{"zero library", "/api/v1/items?library_id=0"},
		{"negative library", "/api/v1/items?library_id=-1"},
		{"malformed library", "/api/v1/items?library_id=abc"},
		{"duplicate library", "/api/v1/items?library_id=" + movieLibrary + "&library_id=" + movieLibrary},
		{"unknown query", "/api/v1/items?library_id=" + movieLibrary + "&token=QUERY_VALUE_CANARY"},
		{"invalid type", "/api/v1/items?library_id=" + movieLibrary + "&type=collection"},
		{"empty type", "/api/v1/items?library_id=" + movieLibrary + "&type="},
		{"invalid sort", "/api/v1/items?library_id=" + movieLibrary + "&sort=random"},
		{"empty sort", "/api/v1/items?library_id=" + movieLibrary + "&sort="},
		{"empty roots", "/api/v1/items?library_id=" + movieLibrary + "&roots="},
		{"numeric roots", "/api/v1/items?library_id=" + movieLibrary + "&roots=1"},
		{"uppercase roots", "/api/v1/items?library_id=" + movieLibrary + "&roots=TRUE"},
		{"empty offset", "/api/v1/items?library_id=" + movieLibrary + "&offset="},
		{"negative offset", "/api/v1/items?library_id=" + movieLibrary + "&offset=-1"},
		{"malformed offset", "/api/v1/items?library_id=" + movieLibrary + "&offset=1.5"},
		{"overflow offset", "/api/v1/items?library_id=" + movieLibrary + "&offset=9223372036854775808"},
		{"empty limit", "/api/v1/items?library_id=" + movieLibrary + "&limit="},
		{"zero limit", "/api/v1/items?library_id=" + movieLibrary + "&limit=0"},
		{"large limit", "/api/v1/items?library_id=" + movieLibrary + "&limit=501"},
		{"malformed limit", "/api/v1/items?library_id=" + movieLibrary + "&limit=ten"},
		{"long search", "/api/v1/items?library_id=" + movieLibrary + "&search=" +
			url.QueryEscape(strings.Repeat("界", v1SearchMaxRunes+1))},
		{"zero item id", "/api/v1/items/0"},
		{"negative item id", "/api/v1/items/-1"},
		{"malformed item id", "/api/v1/items/not-a-number"},
		{"zero progress file", "/api/v1/progress?file_id=0"},
		{"malformed progress file", "/api/v1/progress?file_id=abc"},
		{"duplicate progress file", "/api/v1/progress?file_id=" + fmt.Sprintf("%d", fixture.movieFileID) +
			"&file_id=" + fmt.Sprintf("%d", fixture.movieFileID)},
		{"unknown progress query", "/api/v1/progress?token=QUERY_VALUE_CANARY"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			resp := v1Call(t, adminWeb, http.MethodGet, ts.URL+tc.path, nil, headers)
			v1AssertError(t, resp, http.StatusBadRequest, V1ErrorInvalidRequest)
			v1AssertBodyExcludes(t, resp.Body, "QUERY_VALUE_CANARY")
		})
	}

	invalid := v1Call(t, adminWeb, http.MethodGet,
		ts.URL+"/api/v1/items?library_id="+movieLibrary+"&sort=random", nil, headers)
	v1AssertKeys(t, invalid.JSON, []string{"error"})
	envelope := v1ObjectField(t, invalid.JSON, "error")
	v1AssertKeys(t, envelope, []string{"code", "message", "details"})
	details := v1ObjectField(t, envelope, "details")
	if details["parameter"] != "sort" {
		t.Fatalf("invalid sort details = %v", details)
	}

	missingItem := v1Call(t, adminWeb, http.MethodGet, ts.URL+"/api/v1/items/999999", nil, headers)
	v1AssertError(t, missingItem, http.StatusNotFound, V1ErrorNotFound)

	unknownLibrary := v1Call(t, adminWeb, http.MethodGet, ts.URL+"/api/v1/items?library_id=999999", nil, headers)
	v1AssertError(t, unknownLibrary, http.StatusNotFound, V1ErrorNotFound)
	v1AssertNoStore(t, unknownLibrary.Header, "unknown library")
}

func TestV1ProgressValidationAndOwnerIsolation(t *testing.T) {
	srv, ts := newDeviceAuthServer(t)
	fixture := seedV1LibraryFixture(t, srv)
	adminWeb, _ := v1SetupAdmin(t, ts.URL)
	v1CreateViewer(t, ts.URL, adminWeb, "progress-alice", "alice-pass")
	v1CreateViewer(t, ts.URL, adminWeb, "progress-bob", "bob-pass")
	aliceWeb, _ := v1Login(t, ts.URL, "progress-alice", "alice-pass")
	bobWeb, _ := v1Login(t, ts.URL, "progress-bob", "bob-pass")
	aliceHeaders, _ := v1NewTestDevice(t, ts.URL, aliceWeb, "Alice Device")
	bobHeaders, _ := v1NewTestDevice(t, ts.URL, bobWeb, "Bob Device")

	aliceMe := v1Call(t, aliceWeb, http.MethodGet, ts.URL+"/api/v1/me", nil, aliceHeaders)
	if aliceMe.Status != http.StatusOK {
		t.Fatalf("viewer me status = %d; body %s", aliceMe.Status, aliceMe.Body)
	}
	aliceUser := v1ObjectField(t, aliceMe.JSON, "user")
	v1AssertKeys(t, aliceUser, []string{"id", "name", "role"})
	if aliceUser["name"] != "progress-alice" || aliceUser["role"] != models.RoleUser {
		t.Fatalf("unexpected viewer identity: %v", aliceUser)
	}

	progressPath := fmt.Sprintf("%s/api/v1/progress/%d", ts.URL, fixture.movieFileID)
	saved := v1Call(t, bobWeb, http.MethodPut, progressPath, map[string]any{
		"position": 45.5,
		"duration": 100.0,
	}, bobHeaders)
	if saved.Status != http.StatusOK {
		t.Fatalf("save progress status = %d; body %s", saved.Status, saved.Body)
	}
	v1AssertKeys(t, saved.JSON, []string{"ok"})
	if saved.JSON["ok"] != true {
		t.Fatalf("save progress response = %v", saved.JSON)
	}

	bobProgress := v1Call(t, bobWeb, http.MethodGet,
		fmt.Sprintf("%s/api/v1/progress?file_id=%d", ts.URL, fixture.movieFileID), nil, bobHeaders)
	if bobProgress.Status != http.StatusOK {
		t.Fatalf("bob progress status = %d; body %s", bobProgress.Status, bobProgress.Body)
	}
	v1AssertKeys(t, bobProgress.JSON, []string{"file_id", "item_id", "position", "duration", "updated_at"})
	if bobProgress.JSON["position"] != 45.5 || bobProgress.JSON["duration"] != 100.0 {
		t.Fatalf("bob progress = %v", bobProgress.JSON)
	}

	bobStatus, _, bobList, bobBody := v1ArrayCall(
		t, bobWeb, ts.URL+"/api/v1/progress", bobHeaders,
	)
	if bobStatus != http.StatusOK || len(bobList) != 1 {
		t.Fatalf("bob progress list status/body = %d %s", bobStatus, bobBody)
	}
	bobEntry := bobList[0].(map[string]any)
	if _, leaked := bobEntry["user_id"]; leaked {
		t.Fatalf("progress list leaked user_id: %v", bobEntry)
	}

	aliceProgress := v1Call(t, aliceWeb, http.MethodGet,
		fmt.Sprintf("%s/api/v1/progress?file_id=%d", ts.URL, fixture.movieFileID), nil, aliceHeaders)
	if aliceProgress.Status != http.StatusOK {
		t.Fatalf("alice progress status = %d; body %s", aliceProgress.Status, aliceProgress.Body)
	}
	v1AssertKeys(t, aliceProgress.JSON, []string{"file_id", "position", "duration"})
	if aliceProgress.JSON["file_id"] != float64(fixture.movieFileID) ||
		aliceProgress.JSON["position"] != 0.0 || aliceProgress.JSON["duration"] != 0.0 {
		t.Fatalf("alice must not see bob's progress: %v", aliceProgress.JSON)
	}

	aliceStatus, _, aliceList, aliceBody := v1ArrayCall(
		t, aliceWeb, ts.URL+"/api/v1/progress", aliceHeaders,
	)
	if aliceStatus != http.StatusOK || len(aliceList) != 0 {
		t.Fatalf("alice progress list status/body = %d %s", aliceStatus, aliceBody)
	}

	cases := []struct {
		name       string
		path       string
		body       any
		headers    map[string]string
		wantStatus int
		wantCode   V1ErrorCode
	}{
		{"zero file id", "/api/v1/progress/0", map[string]any{"position": 1, "duration": 2}, nil, 400, V1ErrorInvalidRequest},
		{"negative file id", "/api/v1/progress/-1", map[string]any{"position": 1, "duration": 2}, nil, 400, V1ErrorInvalidRequest},
		{"malformed file id", "/api/v1/progress/nope", map[string]any{"position": 1, "duration": 2}, nil, 400, V1ErrorInvalidRequest},
		{"unknown file", "/api/v1/progress/999999", map[string]any{"position": 1, "duration": 2}, nil, 404, V1ErrorNotFound},
		{"unknown query", fmt.Sprintf("/api/v1/progress/%d?token=QUERY_VALUE_CANARY", fixture.movieFileID), map[string]any{"position": 1, "duration": 2}, nil, 400, V1ErrorInvalidRequest},
		{"extra field", fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), map[string]any{"position": 1, "duration": 2, "user_id": 999}, nil, 400, V1ErrorInvalidRequest},
		{"zero duration", fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), map[string]any{"position": 0, "duration": 0}, nil, 400, V1ErrorInvalidRequest},
		{"negative position", fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), map[string]any{"position": -1, "duration": 10}, nil, 400, V1ErrorInvalidRequest},
		{"position past duration", fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), map[string]any{"position": 11, "duration": 10}, nil, 400, V1ErrorInvalidRequest},
		{"NaN position", fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), []byte(`{"position":NaN,"duration":10}`), nil, 400, V1ErrorInvalidRequest},
		{"infinite duration", fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), []byte(`{"position":1,"duration":Infinity}`), nil, 400, V1ErrorInvalidRequest},
		{"missing position", fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), map[string]any{"duration": 10}, nil, 400, V1ErrorInvalidRequest},
		{"null position", fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), map[string]any{"position": nil, "duration": 10}, nil, 400, V1ErrorInvalidRequest},
		{"missing duration", fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), map[string]any{"position": 1}, nil, 400, V1ErrorInvalidRequest},
		{"null duration", fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), map[string]any{"position": 1, "duration": nil}, nil, 400, V1ErrorInvalidRequest},
		{"wrong field case", fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), map[string]any{"Position": 1, "Duration": 10}, nil, 400, V1ErrorInvalidRequest},
		{"duplicate position", fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), []byte(`{"position":1,"position":2,"duration":10}`), nil, 400, V1ErrorInvalidRequest},
		{"wrong content type", fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), map[string]any{"position": 1, "duration": 10}, map[string]string{"Content-Type": "text/plain"}, 400, V1ErrorInvalidRequest},
		{"missing body", fmt.Sprintf("/api/v1/progress/%d", fixture.movieFileID), nil, nil, 400, V1ErrorInvalidRequest},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			callHeaders := map[string]string{}
			for key, value := range aliceHeaders {
				callHeaders[key] = value
			}
			for key, value := range tc.headers {
				callHeaders[key] = value
			}
			resp := v1Call(t, aliceWeb, http.MethodPut, ts.URL+tc.path, tc.body, callHeaders)
			v1AssertError(t, resp, tc.wantStatus, tc.wantCode)
			privateValues := append([]string{"QUERY_VALUE_CANARY"}, fixture.privateValues...)
			v1AssertBodyExcludes(t, resp.Body, privateValues...)
		})
	}
}

func TestV1ProgressListIncludesShortProgress(t *testing.T) {
	srv, ts := newDeviceAuthServer(t)
	fixture := seedV1LibraryFixture(t, srv)
	adminWeb, _ := v1SetupAdmin(t, ts.URL)
	headers, _ := v1NewTestDevice(t, ts.URL, adminWeb, "Short Progress Device")

	saved := v1Call(t, adminWeb, http.MethodPut,
		fmt.Sprintf("%s/api/v1/progress/%d", ts.URL, fixture.movieFileID),
		map[string]any{"position": 10, "duration": 100}, headers)
	if saved.Status != http.StatusOK {
		t.Fatalf("save short progress status = %d; body %s", saved.Status, saved.Body)
	}

	status, _, list, body := v1ArrayCall(t, adminWeb, ts.URL+"/api/v1/progress", headers)
	if status != http.StatusOK || len(list) != 1 {
		t.Fatalf("progress list status/body = %d %s, want one short-progress row", status, body)
	}
	entry := list[0].(map[string]any)
	if entry["position"] != 10.0 || entry["duration"] != 100.0 {
		t.Fatalf("short progress was not preserved: %v", entry)
	}
}

func TestV1UnknownRoutesAndMethodsUseStableEnvelope(t *testing.T) {
	_, ts := newDeviceAuthServer(t)

	cases := []struct {
		name       string
		method     string
		path       string
		wantStatus int
		wantCode   V1ErrorCode
		wantAllow  string
	}{
		{
			name: "unknown route", method: http.MethodGet, path: "/api/v1/not-a-route",
			wantStatus: http.StatusNotFound, wantCode: V1ErrorNotFound,
		},
		{
			name: "api root", method: http.MethodGet, path: "/api/v1",
			wantStatus: http.StatusNotFound, wantCode: V1ErrorNotFound,
		},
		{
			name: "wrong method", method: http.MethodPost, path: "/api/v1/me",
			wantStatus: http.StatusMethodNotAllowed, wantCode: V1ErrorInvalidRequest,
			wantAllow: "GET, HEAD",
		},
		{
			name: "wrong dynamic method", method: http.MethodGet, path: "/api/v1/progress/1",
			wantStatus: http.StatusMethodNotAllowed, wantCode: V1ErrorInvalidRequest,
			wantAllow: "PUT",
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			resp := v1Call(t, http.DefaultClient, tc.method, ts.URL+tc.path, nil, nil)
			v1AssertError(t, resp, tc.wantStatus, tc.wantCode)
			if resp.Header.Get("Cache-Control") != "no-store" {
				t.Fatalf("Cache-Control = %q, want no-store", resp.Header.Get("Cache-Control"))
			}
			if tc.wantAllow != "" && resp.Header.Get("Allow") != tc.wantAllow {
				t.Fatalf("Allow = %q, want %q", resp.Header.Get("Allow"), tc.wantAllow)
			}
		})
	}
}

func TestV1MediaLabelsNeverDeriveFromPaths(t *testing.T) {
	const pathCanary = "PRIVATE_PATH_SEGMENT-rip"
	file := models.MediaFile{
		Path:  "/private/" + pathCanary + "/[PRIVATE-GROUP]/movie.mkv",
		Probe: `{"streams":[{"codec_type":"video","codec_name":"h264","width":1920,"height":1080}]}`,
	}
	if got := v1MediaLabel(file); got != "AVC · 1080p" {
		t.Fatalf("v1MediaLabel = %q, want technical probe-only label", got)
	}
	file.Probe = ""
	label := v1MediaLabel(file)
	if label != "默认版本" || strings.Contains(label, "PRIVATE") || strings.Contains(label, pathCanary) {
		t.Fatalf("path-derived fallback label = %q", label)
	}

	item := v1ItemFromModel(models.Item{SourceType: pathCanary})
	if item.SourceType != "" {
		t.Fatalf("unexpected source type leaked through the v1 DTO: %q", item.SourceType)
	}
}

func TestV1HiddenBrowseLibrariesAreNotFound(t *testing.T) {
	srv, ts := newDeviceAuthServer(t)
	fixture := seedV1LibraryFixture(t, srv)
	adminWeb, _ := v1SetupAdmin(t, ts.URL)
	headers, _ := v1NewTestDevice(t, ts.URL, adminWeb, "Hidden Library Device")

	me := v1Call(t, adminWeb, http.MethodGet, ts.URL+"/api/v1/me", nil, headers)
	if me.Status != http.StatusOK {
		t.Fatalf("me status = %d; body %s", me.Status, me.Body)
	}
	userID := v1IntField(t, v1ObjectField(t, me.JSON, "user"), "id")
	if err := srv.Store.SaveProgress(&models.Progress{
		UserID: userID, FileID: fixture.hiddenFileID, ItemID: fixture.hiddenItemID,
		Position: 45, Duration: 100,
	}); err != nil {
		t.Fatalf("save hidden progress: %v", err)
	}

	cases := []struct {
		name   string
		method string
		path   string
		body   any
	}{
		{
			name: "hidden library item list", method: http.MethodGet,
			path: fmt.Sprintf("/api/v1/items?library_id=%d", fixture.hiddenLibraryID),
		},
		{
			name: "hidden item detail", method: http.MethodGet,
			path: fmt.Sprintf("/api/v1/items/%d", fixture.hiddenItemID),
		},
		{
			name: "hidden item artwork", method: http.MethodGet,
			path: fmt.Sprintf("/api/v1/items/%d/artwork/poster", fixture.hiddenItemID),
		},
		{
			name: "hidden progress read", method: http.MethodGet,
			path: fmt.Sprintf("/api/v1/progress?file_id=%d", fixture.hiddenFileID),
		},
		{
			name: "hidden progress write", method: http.MethodPut,
			path: fmt.Sprintf("/api/v1/progress/%d", fixture.hiddenFileID),
			body: map[string]any{"position": 45, "duration": 100},
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			resp := v1Call(t, adminWeb, tc.method, ts.URL+tc.path, tc.body, headers)
			v1AssertError(t, resp, http.StatusNotFound, V1ErrorNotFound)
			v1AssertBodyExcludes(t, resp.Body, fixture.privateValues...)
		})
	}

	status, _, list, body := v1ArrayCall(t, adminWeb, ts.URL+"/api/v1/progress", headers)
	if status != http.StatusOK || len(list) != 0 {
		t.Fatalf("progress list status/body = %d %s, want hidden row omitted", status, body)
	}

	home := v1Call(t, adminWeb, http.MethodGet, ts.URL+"/api/v1/home", nil, headers)
	if home.Status != http.StatusOK {
		t.Fatalf("home status = %d; body %s", home.Status, home.Body)
	}
	if got := len(v1ArrayField(t, home.JSON, "continue_watching")); got != 0 {
		t.Fatalf("continue_watching length = %d, want hidden row omitted", got)
	}
	for _, key := range []string{"recent_movies", "recent_shows"} {
		for _, raw := range v1ArrayField(t, home.JSON, key) {
			item, ok := raw.(map[string]any)
			if !ok {
				t.Fatalf("%s entry is not an object: %v", key, raw)
			}
			if v1IntField(t, item, "id") == fixture.hiddenItemID {
				t.Fatalf("%s leaked hidden item: %v", key, item)
			}
		}
	}
}

func TestV1ItemArtworkDeviceBearerSuccessAndMissing(t *testing.T) {
	srv, ts := newDeviceAuthServer(t)
	fixture := seedV1LibraryFixture(t, srv)
	adminWeb, _ := v1SetupAdmin(t, ts.URL)
	headers, _ := v1NewTestDevice(t, ts.URL, adminWeb, "Artwork Device")

	// A 1x1 JPEG. The fixture uses the same .jpg extension as the cached
	// artwork the metadata manager writes, so the content type is realistic.
	const onePixelJPEG = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAP//////////////////////////////////////////////////////////////////////////////////////2wBDAf//////////////////////////////////////////////////////////////////////////////////////wAARCAABAAEDASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAX/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/9oADAMBAAIQAxAAAAF//8QAFBABAAAAAAAAAAAAAAAAAAAAAP/aAAgBAQABBQJ//8QAFBEBAAAAAAAAAAAAAAAAAAAAAP/aAAgBAwEBPwF//8QAFBEBAAAAAAAAAAAAAAAAAAAAAP/aAAgBAgEBPwF//8QAFBABAAAAAAAAAAAAAAAAAAAAAP/aAAgBAQAGPwJ//8QAFBABAAAAAAAAAAAAAAAAAAAAAP/aAAgBAQABPyF//9oADAMBAAIAAwAAABD/xAAUEQEAAAAAAAAAAAAAAAAAAAAA/9oACAEDAQE/EH//xAAUEQEAAAAAAAAAAAAAAAAAAAAA/9oACAECAQE/EH//xAAUEAEAAAAAAAAAAAAAAAAAAAAA/9oACAEBAAE/EH//2Q=="
	imageData, err := base64.StdEncoding.DecodeString(onePixelJPEG)
	if err != nil {
		t.Fatalf("decode JPEG fixture: %v", err)
	}
	imagesDir := srv.Cfg.ImagesDir()
	if err := os.MkdirAll(imagesDir, 0o755); err != nil {
		t.Fatalf("create images dir: %v", err)
	}
	if err := os.WriteFile(filepath.Join(imagesDir, "poster-safe.jpg"), imageData, 0o644); err != nil {
		t.Fatalf("write poster fixture: %v", err)
	}
	if err := os.WriteFile(filepath.Join(imagesDir, "backdrop-safe.jpg"), imageData, 0o644); err != nil {
		t.Fatalf("write backdrop fixture: %v", err)
	}
	// Native clients require the declared MIME and magic bytes to agree. A PNG
	// left behind under a historical .jpg cache name must still be labelled
	// image/png, otherwise a valid poster becomes a 502 in the Rust bridge.
	pngData := []byte("\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01")
	if err := os.WriteFile(filepath.Join(imagesDir, "tmdb_424242_still.jpg"), pngData, 0o644); err != nil {
		t.Fatalf("write mismatched PNG fixture: %v", err)
	}
	if err := os.WriteFile(filepath.Join(imagesDir, "unsafe-active.jpg"), []byte("<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"), 0o644); err != nil {
		t.Fatalf("write active-content fixture: %v", err)
	}
	secretPath := filepath.Join(t.TempDir(), "outside-images.jpg")
	if err := os.WriteFile(secretPath, imageData, 0o644); err != nil {
		t.Fatalf("write outside-images fixture: %v", err)
	}

	cases := []struct {
		name     string
		kind     string
		wantType string
		missing  bool
	}{
		{name: "poster", kind: "poster", wantType: "image/jpeg"},
		{name: "backdrop", kind: "backdrop", wantType: "image/jpeg"},
		{name: "missing still", kind: "still", missing: true},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			status, responseHeaders, body := v1RawCall(t, adminWeb, http.MethodGet,
				fmt.Sprintf("%s/api/v1/items/%d/artwork/%s", ts.URL, fixture.movieID, tc.kind), headers)
			if tc.missing {
				if status != http.StatusNotFound {
					t.Fatalf("status = %d, want 404; body %s", status, body)
				}
				if responseHeaders.Get("Cache-Control") != "no-store" ||
					responseHeaders.Get("Pragma") != "no-cache" {
					t.Fatalf("missing artwork cache headers = %v", responseHeaders)
				}
				if !bytes.Contains(body, []byte(`"code":"not_found"`)) {
					t.Fatalf("missing artwork body is not not_found: %s", body)
				}
				return
			}
			if status != http.StatusOK {
				t.Fatalf("status = %d, want 200; body %s", status, body)
			}
			if got := responseHeaders.Get("Content-Type"); !strings.HasPrefix(got, tc.wantType) {
				t.Fatalf("Content-Type = %q, want prefix %q", got, tc.wantType)
			}
			if got := responseHeaders.Get("Cache-Control"); got != "private, max-age=300" {
				t.Fatalf("Cache-Control = %q", got)
			}
			if got := responseHeaders.Get("X-Content-Type-Options"); got != "nosniff" {
				t.Fatalf("X-Content-Type-Options = %q", got)
			}
			if !bytes.Equal(body, imageData) {
				t.Fatalf("artwork body does not match fixture (got %d bytes)", len(body))
			}
		})
	}

	// A malformed cached name must never turn an authenticated artwork request
	// into arbitrary filesystem access.
	for _, stored := range []string{"../" + filepath.Base(secretPath), secretPath} {
		if err := srv.Store.UpdateItemMeta(&models.Item{
			ID: fixture.movieID, LibraryID: fixture.movieLibraryID, Type: "movie",
			Name: "Fixture Movie", PosterPath: stored,
		}); err != nil {
			t.Fatalf("set unsafe poster path %q: %v", stored, err)
		}
		status, responseHeaders, body := v1RawCall(t, adminWeb, http.MethodGet,
			fmt.Sprintf("%s/api/v1/items/%d/artwork/poster", ts.URL, fixture.movieID), headers)
		if status != http.StatusNotFound || !bytes.Contains(body, []byte(`"code":"not_found"`)) {
			t.Fatalf("unsafe poster %q status/body = %d/%s, want 404 not_found", stored, status, body)
		}
		if responseHeaders.Get("Cache-Control") != "no-store" || bytes.Equal(body, imageData) {
			t.Fatalf("unsafe poster %q leaked bytes or cache headers: %v", stored, responseHeaders)
		}
	}
	if err := srv.Store.UpdateItemMeta(&models.Item{
		ID: fixture.movieID, LibraryID: fixture.movieLibraryID, Type: "movie",
		Name: "Fixture Movie", PosterPath: "poster-safe.jpg",
	}); err != nil {
		t.Fatalf("restore poster path: %v", err)
	}
	if err := srv.Store.UpdateItemMeta(&models.Item{
		ID: fixture.movieID, LibraryID: fixture.movieLibraryID, Type: "movie",
		Name: "Fixture Movie", PosterPath: "tmdb_424242_still.jpg",
	}); err != nil {
		t.Fatalf("set mismatched PNG cache name: %v", err)
	}
	mimeStatus, mimeHeaders, mimeBody := v1RawCall(t, adminWeb, http.MethodGet,
		fmt.Sprintf("%s/api/v1/items/%d/artwork/poster", ts.URL, fixture.movieID), headers)
	if mimeStatus != http.StatusOK || mimeHeaders.Get("Content-Type") != "image/png" ||
		!bytes.Equal(mimeBody, pngData) {
		t.Fatalf("mismatched PNG cache = %d/%q, body %d bytes", mimeStatus, mimeHeaders.Get("Content-Type"), len(mimeBody))
	}
	if err := srv.Store.UpdateItemMeta(&models.Item{
		ID: fixture.movieID, LibraryID: fixture.movieLibraryID, Type: "movie",
		Name: "Fixture Movie", PosterPath: "poster-safe.jpg",
	}); err != nil {
		t.Fatalf("restore poster path after MIME test: %v", err)
	}
	if err := srv.Store.UpdateItemMeta(&models.Item{
		ID: fixture.movieID, LibraryID: fixture.movieLibraryID, Type: "movie",
		Name: "Fixture Movie", PosterPath: "unsafe-active.jpg",
	}); err != nil {
		t.Fatalf("set active-content cache name: %v", err)
	}
	activeStatus, activeHeaders, activeBody := v1RawCall(t, adminWeb, http.MethodGet,
		fmt.Sprintf("%s/api/v1/items/%d/artwork/poster", ts.URL, fixture.movieID), headers)
	if activeStatus != http.StatusNotFound ||
		activeHeaders.Get("Cache-Control") != "no-store" ||
		!bytes.Contains(activeBody, []byte(`"code":"not_found"`)) {
		t.Fatalf("active-content cache = %d/%q, body %s", activeStatus, activeHeaders.Get("Content-Type"), activeBody)
	}
	if err := srv.Store.UpdateItemMeta(&models.Item{
		ID: fixture.movieID, LibraryID: fixture.movieLibraryID, Type: "movie",
		Name: "Fixture Movie", PosterPath: "poster-safe.jpg",
	}); err != nil {
		t.Fatalf("restore poster path after active-content test: %v", err)
	}

	headStatus, headHeaders, headBody := v1RawCall(t, adminWeb, http.MethodHead,
		fmt.Sprintf("%s/api/v1/items/%d/artwork/poster", ts.URL, fixture.movieID), headers)
	if headStatus != http.StatusOK || len(headBody) != 0 {
		t.Fatalf("HEAD status/body = %d/%d bytes, want 200 with no body", headStatus, len(headBody))
	}
	if headHeaders.Get("Cache-Control") != "private, max-age=300" ||
		headHeaders.Get("X-Content-Type-Options") != "nosniff" ||
		!strings.HasPrefix(headHeaders.Get("Content-Type"), "image/jpeg") {
		t.Fatalf("HEAD headers = %v", headHeaders)
	}
}

func TestV1ItemArtworkRejectsInvalidAndHiddenRequests(t *testing.T) {
	srv, ts := newDeviceAuthServer(t)
	fixture := seedV1LibraryFixture(t, srv)
	adminWeb, _ := v1SetupAdmin(t, ts.URL)
	headers, _ := v1NewTestDevice(t, ts.URL, adminWeb, "Artwork Boundary Device")

	validPath := fmt.Sprintf("%s/api/v1/items/%d/artwork/poster", ts.URL, fixture.movieID)
	for _, tc := range []struct {
		name       string
		path       string
		wantStatus int
	}{
		{"invalid kind", strings.TrimSuffix(validPath, "poster") + "cover", http.StatusBadRequest},
		{"empty kind", strings.TrimSuffix(validPath, "poster"), http.StatusNotFound},
		{"other kind", strings.TrimSuffix(validPath, "poster") + "fanart", http.StatusBadRequest},
		{"zero id", strings.Replace(validPath, fmt.Sprintf("/%d/", fixture.movieID), "/0/", 1), http.StatusBadRequest},
		{"negative id", strings.Replace(validPath, fmt.Sprintf("/%d/", fixture.movieID), "/-1/", 1), http.StatusBadRequest},
		{"malformed id", strings.Replace(validPath, fmt.Sprintf("/%d/", fixture.movieID), "/not-an-id/", 1), http.StatusBadRequest},
		{"unknown query", validPath + "?token=QUERY_VALUE_CANARY", http.StatusBadRequest},
	} {
		t.Run(tc.name, func(t *testing.T) {
			resp := v1Call(t, adminWeb, http.MethodGet, tc.path, nil, headers)
			if tc.wantStatus == http.StatusNotFound {
				v1AssertError(t, resp, http.StatusNotFound, V1ErrorNotFound)
			} else {
				v1AssertError(t, resp, tc.wantStatus, V1ErrorInvalidRequest)
			}
			v1AssertBodyExcludes(t, resp.Body, "QUERY_VALUE_CANARY")
		})
	}

	unknown := v1Call(t, adminWeb, http.MethodGet,
		fmt.Sprintf("%s/api/v1/items/999999/artwork/poster", ts.URL), nil, headers)
	v1AssertError(t, unknown, http.StatusNotFound, V1ErrorNotFound)

	hidden := v1Call(t, adminWeb, http.MethodGet,
		fmt.Sprintf("%s/api/v1/items/%d/artwork/poster", ts.URL, fixture.hiddenItemID), nil, headers)
	v1AssertError(t, hidden, http.StatusNotFound, V1ErrorNotFound)
	v1AssertBodyExcludes(t, hidden.Body, fixture.privateValues...)

	unauthenticated := v1Call(t, adminWeb, http.MethodGet, validPath, nil, nil)
	v1AssertError(t, unauthenticated, http.StatusUnauthorized, V1ErrorUnauthenticated)
	if unauthenticated.Header.Get("Cache-Control") != "no-store" {
		t.Fatalf("unauthenticated Cache-Control = %q, want no-store", unauthenticated.Header.Get("Cache-Control"))
	}
}

func TestLegacyImageRouteArtworkSelectionIsUnchanged(t *testing.T) {
	srv, ts := newTestServer(t)
	fixture := seedV1LibraryFixture(t, srv)
	imagesDir := srv.Cfg.ImagesDir()
	if err := os.MkdirAll(imagesDir, 0o755); err != nil {
		t.Fatalf("create images dir: %v", err)
	}
	poster := []byte("legacy-jpeg-fixture")
	if err := os.WriteFile(filepath.Join(imagesDir, "poster-safe.jpg"), poster, 0o644); err != nil {
		t.Fatalf("write poster fixture: %v", err)
	}

	for _, kind := range []string{"poster", "cover"} {
		status, headers, body := v1RawCall(t, http.DefaultClient, http.MethodGet,
			fmt.Sprintf("%s/api/img/%d/%s", ts.URL, fixture.movieID, kind), nil)
		if status != http.StatusOK || !strings.HasPrefix(headers.Get("Content-Type"), "image/jpeg") {
			t.Fatalf("legacy kind %q status/type = %d/%q", kind, status, headers.Get("Content-Type"))
		}
		if !bytes.Equal(body, poster) {
			t.Fatalf("legacy kind %q did not serve the poster", kind)
		}
	}

	status, headers, body := v1RawCall(t, http.DefaultClient, http.MethodGet,
		fmt.Sprintf("%s/api/img/%d/still", ts.URL, fixture.movieID), nil)
	if status != http.StatusOK || !strings.HasPrefix(headers.Get("Content-Type"), "image/svg+xml") ||
		!bytes.Contains(body, []byte("暂无海报")) {
		t.Fatalf("legacy missing still = %d/%q, want placeholder", status, headers.Get("Content-Type"))
	}

	status, _, _ = v1RawCall(t, http.DefaultClient, http.MethodGet,
		fmt.Sprintf("%s/api/img/%d/poster", ts.URL, 999999), nil)
	if status != http.StatusNotFound {
		t.Fatalf("legacy unknown item status = %d, want 404", status)
	}
}

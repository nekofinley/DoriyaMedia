package api

import (
	"bytes"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"math"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"doriyamedia/internal/models"
)

const (
	V1ErrorNotFound V1ErrorCode = "not_found"

	v1ItemsDefaultLimit = 100
	v1ItemsMaxLimit     = 500
	v1SearchMaxRunes    = 200
)

type v1MeResponse struct {
	User v1MeUser `json:"user"`
}

type v1MeUser struct {
	ID   int64  `json:"id"`
	Name string `json:"name"`
	Role string `json:"role"`
}

type v1LibraryDTO struct {
	ID        int64     `json:"id"`
	Name      string    `json:"name"`
	Type      string    `json:"type"`
	CreatedAt time.Time `json:"created_at"`
}

type v1ItemDTO struct {
	ID            int64     `json:"id"`
	LibraryID     int64     `json:"library_id"`
	Type          string    `json:"type"`
	ParentID      *int64    `json:"parent_id,omitempty"`
	Name          string    `json:"name"`
	OriginalTitle string    `json:"original_title,omitempty"`
	Year          int       `json:"year,omitempty"`
	TMDBID        int       `json:"tmdb_id,omitempty"`
	BGMID         int       `json:"bgm_id,omitempty"`
	Overview      string    `json:"overview,omitempty"`
	PosterPath    string    `json:"poster_path,omitempty"`
	BackdropPath  string    `json:"backdrop_path,omitempty"`
	StillPath     string    `json:"still_path,omitempty"`
	Rating        float64   `json:"rating,omitempty"`
	Genres        string    `json:"genres,omitempty"`
	Season        int       `json:"season,omitempty"`
	Episode       int       `json:"episode,omitempty"`
	AirDate       string    `json:"air_date,omitempty"`
	AddedAt       time.Time `json:"added_at"`
	SourceType    string    `json:"source_type,omitempty"`
}

type v1SubtitleDTO struct {
	ID          int64  `json:"id"`
	FileID      int64  `json:"file_id"`
	Lang        string `json:"lang,omitempty"`
	Title       string `json:"title,omitempty"`
	Format      string `json:"format,omitempty"`
	Embedded    bool   `json:"embedded"`
	StreamIdx   int    `json:"stream_idx,omitempty"`
	Convertible bool   `json:"convertible"`
}

type v1MediaFileDTO struct {
	ID        int64           `json:"id"`
	Size      int64           `json:"size"`
	MTime     int64           `json:"mtime"`
	Label     string          `json:"label"`
	Media     *mediaSummary   `json:"media,omitempty"`
	Subtitles []v1SubtitleDTO `json:"subtitles"`
}

type v1SeasonDTO struct {
	v1ItemDTO
	Episodes []v1ItemDTO `json:"episodes"`
}

type v1EpisodeDTO struct {
	v1ItemDTO
	Versions []versionDTO `json:"versions,omitempty"`
	FileID   int64        `json:"file_id,omitempty"`
}

type v1ItemDetailResponse struct {
	Item     v1ItemDTO        `json:"item"`
	Library  *v1LibraryDTO    `json:"library"`
	Seasons  []v1SeasonDTO    `json:"seasons,omitempty"`
	Episodes []v1EpisodeDTO   `json:"episodes,omitempty"`
	Show     *v1ItemDTO       `json:"show,omitempty"`
	Files    []v1MediaFileDTO `json:"files,omitempty"`
}

type v1HomeContinue struct {
	Item     v1ItemDTO `json:"item"`
	FileID   int64     `json:"file_id"`
	Position float64   `json:"position"`
	Duration float64   `json:"duration"`
	Percent  float64   `json:"percent"`
}

type v1HomeResponse struct {
	ContinueWatching []v1HomeContinue `json:"continue_watching"`
	RecentMovies     []v1ItemDTO      `json:"recent_movies"`
	RecentShows      []v1ItemDTO      `json:"recent_shows"`
	MovieTotal       int64            `json:"movie_total"`
	ShowTotal        int64            `json:"show_total"`
	Libraries        []v1LibraryDTO   `json:"libraries"`
}

type v1ItemsResponse struct {
	Items []v1ItemDTO `json:"items"`
	Total int         `json:"total"`
}

type v1ProgressDTO struct {
	FileID    int64      `json:"file_id"`
	ItemID    int64      `json:"item_id,omitempty"`
	Position  float64    `json:"position"`
	Duration  float64    `json:"duration"`
	UpdatedAt *time.Time `json:"updated_at,omitempty"`
}

type v1ProgressRequest struct {
	Position *float64 `json:"position"`
	Duration *float64 `json:"duration"`
}

func (r *v1ProgressRequest) UnmarshalJSON(data []byte) error {
	dec := json.NewDecoder(bytes.NewReader(data))
	token, err := dec.Token()
	if err != nil {
		return err
	}
	if delim, ok := token.(json.Delim); !ok || delim != '{' {
		return errors.New("progress body must be a JSON object")
	}
	seen := make(map[string]bool, 2)
	for dec.More() {
		token, err := dec.Token()
		if err != nil {
			return err
		}
		key, ok := token.(string)
		if !ok {
			return errors.New("progress body key must be a string")
		}
		if key != "position" && key != "duration" {
			return fmt.Errorf("unknown field %q", key)
		}
		if seen[key] {
			return fmt.Errorf("duplicate field %q", key)
		}
		seen[key] = true
		var value *float64
		if err := dec.Decode(&value); err != nil {
			return err
		}
		if key == "position" {
			r.Position = value
		} else {
			r.Duration = value
		}
	}
	token, err = dec.Token()
	if err != nil {
		return err
	}
	if delim, ok := token.(json.Delim); !ok || delim != '}' {
		return errors.New("progress body must contain one JSON object")
	}
	return nil
}

type v1ProgressWriteResponse struct {
	OK bool `json:"ok"`
}

func (s *Server) handleV1Me(w http.ResponseWriter, r *http.Request, ctx *v1DeviceAccessContext) {
	if _, ok := v1AllowedQuery(w, r); !ok {
		return
	}
	setV1NoStore(w)
	writeJSON(w, http.StatusOK, v1MeResponse{
		User: v1MeUser{ID: ctx.User.ID, Name: ctx.User.Name, Role: ctx.User.Role},
	})
}

func (s *Server) handleV1Libraries(w http.ResponseWriter, r *http.Request, ctx *v1DeviceAccessContext) {
	if _, ok := v1AllowedQuery(w, r); !ok {
		return
	}
	libs, err := s.v1VisibleLibraries()
	if err != nil {
		writeV1InternalError(w)
		return
	}
	setV1NoStore(w)
	writeJSON(w, http.StatusOK, libs)
}

func (s *Server) handleV1Home(w http.ResponseWriter, r *http.Request, ctx *v1DeviceAccessContext) {
	if _, ok := v1AllowedQuery(w, r); !ok {
		return
	}

	progress, err := s.Store.ProgressByUser(ctx.User.ID)
	if err != nil {
		writeV1InternalError(w)
		return
	}
	continueWatching := make([]v1HomeContinue, 0, 12)
	for _, p := range progress {
		if p.Duration > 0 && p.Position/p.Duration > 0.95 {
			continue
		}
		item, err := s.v1VisibleItemByID(p.ItemID)
		if errors.Is(err, sql.ErrNoRows) {
			continue
		}
		if err != nil {
			writeV1InternalError(w)
			return
		}
		percent := 0.0
		if p.Duration > 0 {
			percent = p.Position / p.Duration * 100
		}
		continueWatching = append(continueWatching, v1HomeContinue{
			Item: v1ItemFromModel(*item), FileID: p.FileID,
			Position: p.Position, Duration: p.Duration, Percent: percent,
		})
		if len(continueWatching) >= 12 {
			break
		}
	}

	recentMovies, err := s.Store.RecentItems("movie", 18)
	if err != nil {
		writeV1InternalError(w)
		return
	}
	recentShows, err := s.Store.RecentItems("show", 18)
	if err != nil {
		writeV1InternalError(w)
		return
	}
	movieTotal, err := s.Store.CountItems("movie")
	if err != nil {
		writeV1InternalError(w)
		return
	}
	showTotal, err := s.Store.CountItems("show")
	if err != nil {
		writeV1InternalError(w)
		return
	}
	libraries, err := s.v1VisibleLibraries()
	if err != nil {
		writeV1InternalError(w)
		return
	}

	setV1NoStore(w)
	writeJSON(w, http.StatusOK, v1HomeResponse{
		ContinueWatching: continueWatching,
		RecentMovies:     v1ItemsFromModels(recentMovies),
		RecentShows:      v1ItemsFromModels(recentShows),
		MovieTotal:       movieTotal,
		ShowTotal:        showTotal,
		Libraries:        libraries,
	})
}

func (s *Server) handleV1Items(w http.ResponseWriter, r *http.Request, ctx *v1DeviceAccessContext) {
	query, ok := v1AllowedQuery(w, r,
		"library_id", "type", "search", "sort", "roots", "offset", "limit")
	if !ok {
		return
	}

	libraryID, ok := v1RequiredPositiveQueryInt(w, query, "library_id")
	if !ok {
		return
	}
	library, err := s.Store.LibraryByID(libraryID)
	if errors.Is(err, sql.ErrNoRows) || (err == nil && !v1LibraryIsVisible(library)) {
		writeV1NotFound(w, "library")
		return
	}
	if err != nil {
		writeV1InternalError(w)
		return
	}
	typ := strings.TrimSpace(query.Get("type"))
	if query.Has("type") && typ == "" {
		writeV1InvalidParameter(w, "type")
		return
	}
	if typ != "" && typ != "movie" && typ != "show" && typ != "season" && typ != "episode" {
		writeV1InvalidParameter(w, "type")
		return
	}
	search := query.Get("search")
	if len([]rune(search)) > v1SearchMaxRunes {
		writeV1InvalidParameter(w, "search")
		return
	}
	sort := strings.TrimSpace(query.Get("sort"))
	if query.Has("sort") && sort == "" {
		writeV1InvalidParameter(w, "sort")
		return
	}
	switch sort {
	case "", "added":
		sort = ""
	case "name", "year", "rating":
	default:
		writeV1InvalidParameter(w, "sort")
		return
	}
	roots := false
	if query.Has("roots") {
		raw := query.Get("roots")
		switch raw {
		case "true":
			roots = true
		case "false":
		default:
			writeV1InvalidParameter(w, "roots")
			return
		}
	}
	offset := 0
	if query.Has("offset") {
		raw := query.Get("offset")
		n, err := strconv.Atoi(raw)
		if err != nil || n < 0 {
			writeV1InvalidParameter(w, "offset")
			return
		}
		offset = n
	}
	limit := v1ItemsDefaultLimit
	if query.Has("limit") {
		raw := query.Get("limit")
		n, err := strconv.Atoi(raw)
		if err != nil || n <= 0 || n > v1ItemsMaxLimit {
			writeV1InvalidParameter(w, "limit")
			return
		}
		limit = n
	}

	items, total, err := s.Store.ItemsByLibrary(libraryID, typ, search, sort, roots, offset, limit)
	if err != nil {
		writeV1InternalError(w)
		return
	}
	setV1NoStore(w)
	writeJSON(w, http.StatusOK, v1ItemsResponse{
		Items: v1ItemsFromModels(items),
		Total: total,
	})
}

func (s *Server) handleV1Item(w http.ResponseWriter, r *http.Request, ctx *v1DeviceAccessContext) {
	if _, ok := v1AllowedQuery(w, r); !ok {
		return
	}
	id, ok := v1PositivePathID(w, r, "id")
	if !ok {
		return
	}
	item, err := s.v1VisibleItemByID(id)
	if errors.Is(err, sql.ErrNoRows) {
		writeV1NotFound(w, "item")
		return
	}
	if err != nil {
		writeV1InternalError(w)
		return
	}

	resp := v1ItemDetailResponse{Item: v1ItemFromModel(*item)}
	if lib, err := s.Store.LibraryByID(item.LibraryID); err == nil {
		safe := v1LibraryFromModel(*lib)
		resp.Library = &safe
	} else if !errors.Is(err, sql.ErrNoRows) {
		writeV1InternalError(w)
		return
	}

	switch item.Type {
	case "show":
		seasons, err := s.Store.ItemChildren(item.ID)
		if err != nil {
			writeV1InternalError(w)
			return
		}
		resp.Seasons = make([]v1SeasonDTO, 0, len(seasons))
		for _, season := range seasons {
			episodes, err := s.Store.ItemChildren(season.ID)
			if err != nil {
				writeV1InternalError(w)
				return
			}
			resp.Seasons = append(resp.Seasons, v1SeasonDTO{
				v1ItemDTO: v1ItemFromModel(season), Episodes: v1ItemsFromModels(episodes),
			})
		}
	case "season":
		episodes, err := s.Store.ItemChildren(item.ID)
		if err != nil {
			writeV1InternalError(w)
			return
		}
		resp.Episodes = make([]v1EpisodeDTO, 0, len(episodes))
		for _, episode := range episodes {
			versions, err := s.v1VersionsForItem(episode.ID)
			if err != nil {
				writeV1InternalError(w)
				return
			}
			var defaultFileID int64
			if len(versions) > 0 {
				defaultFileID = versions[0].ID
				versions[0].Current = true
			}
			resp.Episodes = append(resp.Episodes, v1EpisodeDTO{
				v1ItemDTO: v1ItemFromModel(episode), Versions: versions, FileID: defaultFileID,
			})
		}
		if item.ParentID != nil {
			show, err := s.v1VisibleItemByID(*item.ParentID)
			if err == nil {
				safe := v1ItemFromModel(*show)
				resp.Show = &safe
			} else if !errors.Is(err, sql.ErrNoRows) {
				writeV1InternalError(w)
				return
			}
		}
	default:
		files, err := s.Store.FilesByItem(item.ID)
		if err != nil {
			writeV1InternalError(w)
			return
		}
		resp.Files = make([]v1MediaFileDTO, 0, len(files))
		for _, file := range files {
			subtitles, err := s.Store.SubtitlesByFile(file.ID)
			if err != nil {
				writeV1InternalError(w)
				return
			}
			resp.Files = append(resp.Files, v1MediaFileFromModel(file, subtitles))
		}
	}

	setV1NoStore(w)
	writeJSON(w, http.StatusOK, resp)
}

func (s *Server) handleV1ItemArtwork(w http.ResponseWriter, r *http.Request, ctx *v1DeviceAccessContext) {
	if _, ok := v1AllowedQuery(w, r); !ok {
		return
	}
	id, ok := v1PositivePathID(w, r, "id")
	if !ok {
		return
	}
	kind := r.PathValue("kind")
	switch kind {
	case "poster", "backdrop", "still":
	default:
		writeV1InvalidParameter(w, "kind")
		return
	}
	item, err := s.v1VisibleItemByID(id)
	if errors.Is(err, sql.ErrNoRows) {
		writeV1NotFound(w, "item")
		return
	}
	if err != nil {
		writeV1InternalError(w)
		return
	}

	file, info, err := s.openArtwork(artworkPath(item, kind))
	if err != nil {
		writeV1NotFound(w, "artwork")
		return
	}
	defer file.Close()
	mediaType, ok := artworkMediaType(file)
	if !ok {
		writeV1NotFound(w, "artwork")
		return
	}
	w.Header().Set("Cache-Control", "private, max-age=300")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.Header().Set("Content-Type", mediaType)
	http.ServeContent(w, r, info.Name(), info.ModTime(), file)
}

func (s *Server) handleV1Progress(w http.ResponseWriter, r *http.Request, ctx *v1DeviceAccessContext) {
	query, ok := v1AllowedQuery(w, r, "file_id")
	if !ok {
		return
	}
	if query.Has("file_id") {
		fileID, ok := v1RequiredPositiveQueryInt(w, query, "file_id")
		if !ok {
			return
		}
		file, err := s.v1VisibleFileByID(fileID)
		if errors.Is(err, sql.ErrNoRows) {
			writeV1NotFound(w, "file")
			return
		}
		if err != nil {
			writeV1InternalError(w)
			return
		}
		progress, err := s.Store.ProgressForFile(ctx.User.ID, fileID)
		if errors.Is(err, sql.ErrNoRows) {
			setV1NoStore(w)
			writeJSON(w, http.StatusOK, v1ProgressDTO{FileID: file.ID, Position: 0, Duration: 0})
			return
		}
		if err != nil {
			writeV1InternalError(w)
			return
		}
		setV1NoStore(w)
		writeJSON(w, http.StatusOK, v1ProgressFromModel(*progress))
		return
	}

	progress, err := s.Store.ProgressByUserForClient(ctx.User.ID)
	if err != nil {
		writeV1InternalError(w)
		return
	}
	out := make([]v1ProgressDTO, 0, len(progress))
	for _, item := range progress {
		if _, err := s.v1VisibleItemByID(item.ItemID); errors.Is(err, sql.ErrNoRows) {
			continue
		} else if err != nil {
			writeV1InternalError(w)
			return
		}
		out = append(out, v1ProgressFromModel(item))
	}
	setV1NoStore(w)
	writeJSON(w, http.StatusOK, out)
}

func (s *Server) handleV1PutProgress(w http.ResponseWriter, r *http.Request, ctx *v1DeviceAccessContext) {
	if _, ok := v1AllowedQuery(w, r); !ok {
		return
	}
	fileID, ok := v1PositivePathID(w, r, "file_id")
	if !ok {
		return
	}
	var req v1ProgressRequest
	if err := decodeV1JSON(w, r, &req); err != nil {
		writeV1Error(w, http.StatusBadRequest, V1ErrorInvalidRequest,
			"The request body must be one valid JSON object.", nil)
		return
	}
	if req.Position == nil || req.Duration == nil {
		writeV1Error(w, http.StatusBadRequest, V1ErrorInvalidRequest,
			"The request body must include finite position and duration values.", nil)
		return
	}
	position, duration := *req.Position, *req.Duration
	if math.IsNaN(position) || math.IsInf(position, 0) ||
		math.IsNaN(duration) || math.IsInf(duration, 0) ||
		duration <= 0 || position < 0 || position > duration {
		writeV1Error(w, http.StatusBadRequest, V1ErrorInvalidRequest,
			"The playback progress is outside the valid range.", nil)
		return
	}

	file, err := s.v1VisibleFileByID(fileID)
	if errors.Is(err, sql.ErrNoRows) {
		writeV1NotFound(w, "file")
		return
	}
	if err != nil {
		writeV1InternalError(w)
		return
	}
	progress := &models.Progress{
		UserID: ctx.User.ID, FileID: file.ID, ItemID: file.ItemID,
		Position: position, Duration: duration,
	}
	if err := s.Store.SaveProgress(progress); err != nil {
		writeV1InternalError(w)
		return
	}
	if position >= duration*0.9 && s.BangumiSync != nil {
		if err := s.BangumiSync.EnqueueWatched(ctx.User.ID, file.ID); err != nil {
			log.Printf("Bangumi v1 progress enqueue failed(user=%d file=%d): %v", ctx.User.ID, file.ID, err)
		}
	}
	setV1NoStore(w)
	writeJSON(w, http.StatusOK, v1ProgressWriteResponse{OK: true})
}

func (s *Server) v1VisibleLibraries() ([]v1LibraryDTO, error) {
	libraries, err := s.Store.Libraries()
	if err != nil {
		return nil, err
	}
	out := make([]v1LibraryDTO, 0, len(libraries))
	for _, library := range libraries {
		if !v1LibraryIsVisible(&library) {
			continue
		}
		out = append(out, v1LibraryFromModel(library))
	}
	return out, nil
}

func v1LibraryIsVisible(library *models.Library) bool {
	return library != nil && !strings.HasPrefix(library.Name, "__browse__")
}

func (s *Server) v1VisibleItemByID(id int64) (*models.Item, error) {
	item, err := s.Store.ItemByID(id)
	if err != nil {
		return nil, err
	}
	library, err := s.Store.LibraryByID(item.LibraryID)
	if err != nil {
		return nil, err
	}
	if !v1LibraryIsVisible(library) {
		return nil, sql.ErrNoRows
	}
	return item, nil
}

func (s *Server) v1VisibleFileByID(id int64) (*models.MediaFile, error) {
	file, err := s.Store.FileByID(id)
	if err != nil {
		return nil, err
	}
	if _, err := s.v1VisibleItemByID(file.ItemID); err != nil {
		return nil, err
	}
	return file, nil
}

func v1LibraryFromModel(library models.Library) v1LibraryDTO {
	return v1LibraryDTO{
		ID: library.ID, Name: library.Name, Type: library.Type, CreatedAt: library.CreatedAt,
	}
}

func v1ItemFromModel(item models.Item) v1ItemDTO {
	return v1ItemDTO{
		ID: item.ID, LibraryID: item.LibraryID, Type: item.Type, ParentID: item.ParentID,
		Name: item.Name, OriginalTitle: item.OriginalTitle, Year: item.Year,
		TMDBID: item.TMDBID, BGMID: item.BGMID, Overview: item.Overview,
		PosterPath: item.PosterPath, BackdropPath: item.BackdropPath, StillPath: item.StillPath,
		Rating: item.Rating, Genres: item.Genres, Season: item.Season, Episode: item.Episode,
		AirDate: item.AirDate, AddedAt: item.AddedAt,
		SourceType: v1SafeSourceType(item.SourceType),
	}
}

func v1SafeSourceType(sourceType string) string {
	switch sourceType {
	case "local", "webdav", "openlist", "bilibili":
		return sourceType
	default:
		return ""
	}
}

func v1ItemsFromModels(items []models.Item) []v1ItemDTO {
	out := make([]v1ItemDTO, 0, len(items))
	for _, item := range items {
		out = append(out, v1ItemFromModel(item))
	}
	return out
}

func v1MediaFileFromModel(file models.MediaFile, subtitles []models.Subtitle) v1MediaFileDTO {
	label := v1MediaLabel(file)
	safeSubtitles := make([]v1SubtitleDTO, 0, len(subtitles))
	for _, subtitle := range subtitles {
		safeSubtitles = append(safeSubtitles, v1SubtitleDTO{
			ID: subtitle.ID, FileID: subtitle.FileID, Lang: subtitle.Lang, Title: subtitle.Title,
			Format: subtitle.Format, Embedded: subtitle.Embedded,
			StreamIdx: subtitle.StreamIdx, Convertible: subtitle.Convertible,
		})
	}
	return v1MediaFileDTO{
		ID: file.ID, Size: file.Size, MTime: file.MTime, Label: label,
		Media: probeSummary(file.Probe), Subtitles: safeSubtitles,
	}
}

func (s *Server) v1VersionsForItem(itemID int64) ([]versionDTO, error) {
	files, err := s.Store.FilesByItem(itemID)
	if err != nil {
		return nil, err
	}
	labels := make([]string, len(files))
	counts := make(map[string]int, len(files))
	for i, file := range files {
		labels[i] = v1MediaLabel(file)
		counts[labels[i]]++
	}
	out := make([]versionDTO, 0, len(files))
	for i, file := range files {
		label := labels[i]
		if counts[label] > 1 {
			label += " · " + humanSize(file.Size)
		}
		out = append(out, versionDTO{
			ID: file.ID, Label: label, Size: file.Size, Current: false,
		})
	}
	return out, nil
}

// v1MediaLabel derives only bounded technical labels from probe metadata. The
// native contract must never expose directory names or release-group fragments.
func v1MediaLabel(file models.MediaFile) string {
	summary := probeSummary(file.Probe)
	if summary == nil {
		return "默认版本"
	}
	parts := make([]string, 0, 2)
	if summary.Video != nil {
		switch strings.ToLower(summary.Video.Codec) {
		case "h264", "avc":
			parts = append(parts, "AVC")
		case "hevc", "h265":
			parts = append(parts, "HEVC")
		case "av1":
			parts = append(parts, "AV1")
		case "vp9":
			parts = append(parts, "VP9")
		case "mpeg2video":
			parts = append(parts, "MPEG-2")
		case "mpeg4":
			parts = append(parts, "MPEG-4")
		case "prores":
			parts = append(parts, "ProRes")
		case "vc1":
			parts = append(parts, "VC-1")
		}
		switch {
		case summary.Video.Height >= 2160:
			parts = append(parts, "4K")
		case summary.Video.Height >= 1080:
			parts = append(parts, "1080p")
		case summary.Video.Height >= 720:
			parts = append(parts, "720p")
		case summary.Video.Height >= 480:
			parts = append(parts, "480p")
		}
	}
	if len(parts) == 0 {
		return "默认版本"
	}
	return strings.Join(parts, " · ")
}

func v1ProgressFromModel(progress models.Progress) v1ProgressDTO {
	updatedAt := progress.UpdatedAt
	return v1ProgressDTO{
		FileID: progress.FileID, ItemID: progress.ItemID,
		Position: progress.Position, Duration: progress.Duration, UpdatedAt: &updatedAt,
	}
}

func v1AllowedQuery(w http.ResponseWriter, r *http.Request, allowed ...string) (url.Values, bool) {
	values, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		writeV1InvalidParameter(w, "query")
		return nil, false
	}
	allowedSet := make(map[string]struct{}, len(allowed))
	for _, key := range allowed {
		allowedSet[key] = struct{}{}
	}
	for key, list := range values {
		if _, ok := allowedSet[key]; !ok || len(list) != 1 {
			writeV1InvalidParameter(w, key)
			return nil, false
		}
	}
	return values, true
}

func v1RequiredPositiveQueryInt(w http.ResponseWriter, query url.Values, name string) (int64, bool) {
	raw := query.Get(name)
	if raw == "" {
		writeV1InvalidParameter(w, name)
		return 0, false
	}
	value, err := strconv.ParseInt(raw, 10, 64)
	if err != nil || value <= 0 {
		writeV1InvalidParameter(w, name)
		return 0, false
	}
	return value, true
}

func v1PositivePathID(w http.ResponseWriter, r *http.Request, name string) (int64, bool) {
	raw := r.PathValue(name)
	value, err := strconv.ParseInt(raw, 10, 64)
	if err != nil || value <= 0 {
		writeV1InvalidParameter(w, name)
		return 0, false
	}
	return value, true
}

func writeV1InvalidParameter(w http.ResponseWriter, parameter string) {
	writeV1Error(w, http.StatusBadRequest, V1ErrorInvalidRequest,
		"The request parameter is invalid.", map[string]any{"parameter": parameter})
}

func writeV1NotFound(w http.ResponseWriter, resource string) {
	writeV1Error(w, http.StatusNotFound, V1ErrorNotFound,
		"The requested resource does not exist.", map[string]any{"resource": resource})
}

func writeV1InternalError(w http.ResponseWriter) {
	writeV1Error(w, http.StatusInternalServerError, V1ErrorInternal,
		"The server could not complete the request.", nil)
}

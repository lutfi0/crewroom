package main

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"tailscale.com/client/tailscale/apitype"
	"tailscale.com/tailcfg"
)

func TestOnlyTheOwnersDevicesGetIn(t *testing.T) {
	who := func(user int64, tags ...string) *apitype.WhoIsResponse {
		return &apitype.WhoIsResponse{Node: &tailcfg.Node{Tags: tags}, UserProfile: &tailcfg.UserProfile{ID: tailcfg.UserID(user)}}
	}
	for _, c := range []struct {
		name string
		who  *apitype.WhoIsResponse
		err  error
		want int
	}{
		{"the owner", who(7), nil, http.StatusOK},
		{"another user", who(8), nil, http.StatusForbidden},
		{"a tagged machine", who(7, "tag:server"), nil, http.StatusForbidden},
		{"nobody known", nil, errors.New("unknown"), http.StatusForbidden},
	} {
		whois := func(context.Context, string) (*apitype.WhoIsResponse, error) { return c.who, c.err }
		ok := http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {})
		rec := httptest.NewRecorder()
		ownerOnly(func() int64 { return 7 }, whois, ok).ServeHTTP(rec, httptest.NewRequest("GET", "/", nil))
		if rec.Code != c.want {
			t.Errorf("%s: got %d, want %d", c.name, rec.Code, c.want)
		}
	}
}

func TestAPhoneCannotSpeakForTheHelper(t *testing.T) {
	var got http.Header
	crewroom := httptest.NewServer(http.HandlerFunc(func(_ http.ResponseWriter, r *http.Request) { got = r.Header }))
	defer crewroom.Close()
	req := httptest.NewRequest("GET", "https://crewroom.example/api/status", nil)
	req.Header.Set("X-Crewroom-Secret", "guess")
	req.Header.Set("X-Forwarded-Host", "evil.example")
	toCrewroom(strings.TrimPrefix(crewroom.URL, "http://"), "real").ServeHTTP(httptest.NewRecorder(), req)
	if v := got.Values("X-Crewroom-Secret"); len(v) != 1 || v[0] != "real" {
		t.Errorf("secret: %v", v)
	}
	if v := got.Values("X-Forwarded-Host"); len(v) != 1 || v[0] != "crewroom.example" {
		t.Errorf("host: %v", v)
	}
}

func TestAnswersComeBackWholeAndAClosedCrewroomIsSaid(t *testing.T) {
	picture := []byte{0x89, 'P', 'N', 'G', 0, 1, 2, 255}
	crewroom := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if c, err := r.Cookie("crewroom"); err != nil || c.Value != "key" || r.Header.Get("Origin") != "https://crewroom.example" {
			http.Error(w, "cookie or origin lost", http.StatusTeapot)
			return
		}
		w.Header().Set("Content-Type", "image/png")
		w.Header().Set("Set-Cookie", "crewroom=next; Secure; HttpOnly")
		_, _ = w.Write(picture)
	}))
	through := toCrewroom(strings.TrimPrefix(crewroom.URL, "http://"), "s")
	ask := func() *httptest.ResponseRecorder {
		req := httptest.NewRequest("POST", "https://crewroom.example/api/manager", strings.NewReader(`{"text":"ş"}`))
		req.Header.Set("Cookie", "crewroom=key")
		req.Header.Set("Origin", "https://crewroom.example")
		rec := httptest.NewRecorder()
		through.ServeHTTP(rec, req)
		return rec
	}
	rec := ask()
	if rec.Code != http.StatusOK || rec.Body.String() != string(picture) || rec.Header().Get("Set-Cookie") == "" {
		t.Errorf("got %d %q %v", rec.Code, rec.Body.String(), rec.Header())
	}
	crewroom.Close()
	if rec := ask(); rec.Code != http.StatusBadGateway {
		t.Errorf("with Crewroom gone: %d", rec.Code)
	}
}

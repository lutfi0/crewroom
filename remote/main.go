// crewroom-remote puts Crewroom on the person's own Tailscale network, without the Tailscale app on
// this computer. It listens only inside the tailnet (there is no Funnel here, on purpose) and answers
// only devices signed in as the person who owns this node. What it says goes to stdout, one JSON
// object a line, for Crewroom to read.
//
// Every request let through is passed on to Crewroom, which listens on this computer only.
package main

import (
	"context"
	"encoding/json"
	"flag"
	"io"
	"log"
	"net/http"
	"net/http/httputil"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"tailscale.com/client/tailscale/apitype"
	"tailscale.com/tsnet"
)

var out = struct {
	sync.Mutex
	*json.Encoder
}{Encoder: json.NewEncoder(os.Stdout)}

func say(event, key, value string) {
	out.Lock()
	defer out.Unlock()
	line := map[string]string{"event": event}
	if key != "" {
		line[key] = value
	}
	_ = out.Encode(line)
}

func fail(message string) {
	say("error", "message", message)
	os.Exit(1)
}

// ownerOnly lets through the devices of the person who owns this node, and nobody else: not other
// users of a shared tailnet, and not tagged machines, which belong to no person.
func ownerOnly(owner func() int64, whois func(context.Context, string) (*apitype.WhoIsResponse, error), next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		who, err := whois(r.Context(), r.RemoteAddr)
		if err != nil || who.UserProfile == nil || who.Node == nil || len(who.Node.Tags) > 0 || int64(who.UserProfile.ID) != owner() {
			http.Error(w, "This Crewroom belongs to someone else.", http.StatusForbidden)
			return
		}
		next.ServeHTTP(w, r)
	})
}

// toCrewroom passes a request on, with the secret that shows Crewroom it came through here and the
// name the phone used, which Crewroom checks the page's origin against. Whatever the phone sent
// under those names is dropped.
func toCrewroom(upstream, secret string) http.Handler {
	return &httputil.ReverseProxy{
		Rewrite: func(r *httputil.ProxyRequest) {
			r.SetURL(&url.URL{Scheme: "http", Host: upstream})
			r.Out.Header.Set("X-Forwarded-Host", r.In.Host)
			r.Out.Header.Set("X-Crewroom-Secret", secret)
		},
		ErrorHandler: func(w http.ResponseWriter, _ *http.Request, _ error) {
			http.Error(w, "Crewroom is not answering.", http.StatusBadGateway)
		},
		ErrorLog: log.New(io.Discard, "", 0),
	}
}

func main() {
	home, err := os.UserHomeDir()
	if err != nil {
		fail(err.Error())
	}
	dir := flag.String("dir", filepath.Join(home, ".crewroom", "remote", "ts"), "where the node's keys are kept")
	name := flag.String("name", "crewroom", "the machine name on the tailnet")
	upstream := flag.String("upstream", "", "where Crewroom listens, as 127.0.0.1:port")
	watchStdin := flag.Bool("watch-stdin", false, "exit when stdin closes, that is, when Crewroom goes")
	flag.Parse()
	secret := os.Getenv("CREWROOM_REMOTE_SECRET")
	if !strings.HasPrefix(*upstream, "127.0.0.1:") || secret == "" {
		fail("This program is started by Crewroom.")
	}

	if *watchStdin {
		go func() {
			_, _ = io.Copy(io.Discard, os.Stdin)
			os.Exit(0)
		}()
	}
	if err := os.MkdirAll(*dir, 0o700); err != nil {
		fail(err.Error())
	}

	log.SetOutput(io.Discard)
	node := &tsnet.Server{Dir: *dir, Hostname: *name, Logf: func(string, ...any) {}, UserLogf: func(string, ...any) {}}
	defer node.Close()
	if err := node.Start(); err != nil {
		fail(err.Error())
	}
	client, err := node.LocalClient()
	if err != nil {
		fail(err.Error())
	}

	// Waits for the person to sign in, showing the link to do it with.
	var owner int64
	var domain, shown string
	for {
		st, err := client.StatusWithoutPeers(context.Background())
		if err != nil {
			fail(err.Error())
		}
		if st.AuthURL != "" && st.AuthURL != shown {
			shown = st.AuthURL
			say("login", "url", shown)
		}
		if st.BackendState == "Running" && st.Self != nil {
			owner = int64(st.Self.UserID)
			if len(st.CertDomains) > 0 {
				domain = strings.TrimSuffix(st.CertDomains[0], ".")
				break
			}
			if shown != "no-https" {
				shown = "no-https"
				say("need-https", "url", "https://login.tailscale.com/admin/dns")
			}
		}
		time.Sleep(time.Second)
	}

	listener, err := node.ListenTLS("tcp", ":443")
	if err != nil {
		fail(err.Error())
	}
	// Gets the certificate now: fetched on the phone's first visit it takes long enough that the
	// browser gives up.
	if _, _, err := client.CertPair(context.Background(), domain); err != nil {
		fail(err.Error())
	}
	say("ready", "url", "https://"+domain)
	server := &http.Server{Handler: ownerOnly(func() int64 { return owner }, client.WhoIs, toCrewroom(*upstream, secret)), ReadHeaderTimeout: 10 * time.Second}
	fail(server.Serve(listener).Error())
}

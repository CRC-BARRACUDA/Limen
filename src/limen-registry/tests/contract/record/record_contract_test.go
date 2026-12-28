package handlers

// The answers Limen reads, recorded from this website's handlers.
//
// This file is Limen's, not the website's: scripts/record-website-contract.sh
// copies the website's backend aside, puts this file among its handlers'
// tests, and runs it there. It uses those tests' own helpers and their
// made-up names (the workspace "red", the user "ada"), so nothing here is a
// real user, key or token. Each answer is written as one file:
//
//	{"request": the path asked, "signed_in": whether a token was sent,
//	 "status": the status, "headers": the ones Limen looks at, "body": the body}
//
// A download is two files: the answer, and the bytes beside it ("body_file").
//
// Limen's own client then reads them (src/limen-registry/tests/contract.rs).

import (
	"bytes"
	"encoding/json"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/google/uuid"

	"limen/website/internal/registry"
)

func TestRecordContractForLimen(t *testing.T) {
	out := os.Getenv("LIMEN_CONTRACT_OUT")
	if out == "" {
		t.Skip("LIMEN_CONTRACT_OUT not set")
	}
	e, f := publisherEnv(t)
	f.role = "admin"
	e.allow(true, true)
	_, _, key := newKey(t)
	e.trust(key)
	_, _, old := newKey(t)
	oldID := e.trust(old)
	ada, root := e.session("user-at"), e.session("admin-at")
	const admin = "/api/v1/admin/modules/versions/"

	// red's: probe 0.9.0 and 1.0.0 for everybody, 1.1.0 for its members;
	// tool 1.0.0 for everybody, signed with a key that is compromised later.
	publish := func(name, version string, body map[string]string) string {
		t.Helper()
		id := e.draftOf(ada, key, name, version)
		e.want(name+" "+version, 200, "")(e.confirmed("ada", "POST", redModules+"/versions/"+id+"/publish", ada, body))
		return id
	}
	early := publish("probe", "0.9.0", public)
	publish("probe", "1.0.0", public)
	publish("probe", "1.1.0", private)
	{
		id := e.draftOf(ada, old, "tool", "1.0.0")
		e.want("tool", 200, "")(e.confirmed("ada", "POST", redModules+"/versions/"+id+"/publish", ada, public))
	}

	// The team's: sysinfo 1.9.0 and 2.0.0.
	var teams []string
	for _, version := range []string{"1.9.0", "2.0.0"} {
		w, body := e.upload(root, e.scriptModule("sysinfo", version, ""))
		if w.Code != 201 {
			t.Fatalf("the team uploads %s: %d %v", version, w.Code, body)
		}
		id := body["id"].(string)
		e.want("the team publishes "+version, 200, "")(e.confirmed("root", "POST", admin+id+"/publish", root, nil))
		teams = append(teams, id)
	}

	// Revoked: red's probe 0.9.0 and the team's sysinfo 1.9.0, by the
	// platform; and everything signed with red's old key, which is compromised.
	e.want("revoke red's", 200, "")(e.confirmed("root", "POST", admin+early+"/revoke", root, map[string]any{"reason": "It deletes files."}))
	e.want("revoke the team's", 200, "")(e.confirmed("root", "POST", admin+teams[0]+"/revoke", root, map[string]any{"reason": "It leaks a token."}))
	if _, _, err := e.api.registry.Store().RevokeWorkspaceKey(t.Context(), uuid.MustParse(wsRed), oldID, registry.KeyCompromised, userID); err != nil {
		t.Fatal(err)
	}
	e.api.public.invalidate()

	// A release of Limen itself.
	w, draft := e.uploadRelease(root, e.releaseFiles("0.40.0"))
	if w.Code != http.StatusCreated {
		t.Fatalf("release: %d %v", w.Code, draft)
	}
	if w, body := e.do(req{method: http.MethodPost, path: "/api/v1/admin/releases/" + draft["id"].(string) + "/publish", session: root,
		headers: map[string]string{stepUpHeader: "su-release"}}); w.Code != 200 {
		t.Fatalf("publish the release: %d %v", w.Code, body)
	}

	if err := os.MkdirAll(out, 0o755); err != nil {
		t.Fatal(err)
	}
	save := func(name, path, token string, status int) {
		t.Helper()
		w, _ := e.ask(path, token)
		if w.Code != status {
			t.Errorf("%s: GET %s answered %d, not %d: %s", name, path, w.Code, status, w.Body.String())
			return
		}
		headers := map[string]string{}
		for _, h := range []string{"ETag", "Cache-Control", "WWW-Authenticate", "Retry-After", "Content-Type"} {
			if v := w.Header().Get(h); v != "" {
				headers[h] = v
			}
		}
		answer := map[string]any{"request": path, "signed_in": token != "", "status": w.Code, "headers": headers}
		if raw := w.Body.Bytes(); json.Valid(raw) {
			answer["body"] = json.RawMessage(raw)
		} else if file, isFile := strings.CutSuffix(name, "-source"); isFile {
			// A download: the bytes beside the answer, as they came.
			answer["body_file"] = file + ".tar.gz"
			if err := os.WriteFile(filepath.Join(out, file+".tar.gz"), raw, 0o644); err != nil {
				t.Fatal(err)
			}
		} else {
			answer["body_text"] = string(raw)
		}
		var text bytes.Buffer
		enc := json.NewEncoder(&text)
		enc.SetEscapeHTML(false)
		enc.SetIndent("", "  ")
		if err := enc.Encode(answer); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(out, name+".json"), text.Bytes(), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	const member = "/api/v1/workspaces/" + wsRed

	// What anybody is shown.
	save("catalogue", "/api/v1/modules", "", 200)
	save("module-team", "/api/v1/modules/barracuda/sysinfo", "", 200)
	save("module-organization", "/api/v1/modules/red/probe", "", 200)
	save("version-team", "/api/v1/modules/barracuda/sysinfo/versions/2.0.0", "", 200)
	save("version-team-latest", "/api/v1/modules/barracuda/sysinfo/versions/latest", "", 200)
	save("version-organization", "/api/v1/modules/red/probe/versions/1.0.0", "", 200)
	save("version-organization-latest", "/api/v1/modules/red/probe/versions/latest", "", 200)
	save("version-organization-source", "/api/v1/modules/red/probe/versions/1.0.0/source", "", 200)
	save("revocations", "/api/v1/revocations", "", 200)
	save("keys", member+"/keys", "", 200)
	save("limen-release-latest", "/api/v1/limen/releases/latest", "", 200)
	save("limen-release", "/api/v1/limen/releases/0.40.0", "", 200)

	// What a member is shown.
	save("workspaces", "/api/v1/workspaces", "user-at", 200)
	save("member-catalogue", member+"/modules", "user-at", 200)
	save("member-module", member+"/modules/red/probe", "user-at", 200)
	save("member-version", member+"/modules/red/probe/versions/1.1.0", "user-at", 200)
	save("member-version-latest", member+"/modules/red/probe/versions/latest", "user-at", 200)
	save("member-version-source", member+"/modules/red/probe/versions/1.1.0/source", "user-at", 200)
	save("member-revocations", member+"/revocations", "user-at", 200)
	save("member-keys", member+"/keys", "user-at", 200)

	// Each refusal Limen tells apart.
	save("error-module-not-found", "/api/v1/modules/red/nothing", "", 404)
	save("error-version-not-found", "/api/v1/modules/barracuda/sysinfo/versions/9.9.9", "", 404)
	save("error-private-version-asked-publicly", "/api/v1/modules/red/probe/versions/1.1.0", "", 404)
	save("error-revoked-version", "/api/v1/modules/red/probe/versions/0.9.0", "", 404)
	save("error-asset-not-found", "/api/v1/modules/barracuda/sysinfo/versions/2.0.0/assets/none.so", "", 404)
	save("error-release-not-found", "/api/v1/limen/releases/9.9.9", "", 404)
	save("error-not-a-registry-route", "/api/v1/nothing-here", "", 404)
	save("error-unauthorized", "/api/v1/workspaces", "", 401)
	save("error-unauthorized-bad-token", member+"/modules", "nonsense", 401)
	save("error-workspace-not-found", member+"/modules", "admin-at", 404)
	save("error-member-module-not-found", member+"/modules/red/nothing", "user-at", 404)
	f.status = http.StatusBadGateway
	save("error-workspace-unavailable", member+"/modules", "user-at", 503)
	f.status = http.StatusOK

	// Last: red no longer exists on the platform. Its public module stays,
	// and says so.
	f.slugs = []string{"blue"}
	e.api.Sweep(t.Context())
	e.api.public.invalidate()
	save("module-publisher-gone", "/api/v1/modules/red/probe", "", 200)
	save("catalogue-publisher-gone", "/api/v1/modules", "", 200)
}

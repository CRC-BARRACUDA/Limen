//! The bridge back to the host: calling other modules, asking for
//! privileges, writing to the log.

use core::ffi::c_void;

use crate::*;

/// A bridge back to the host, for calling other modules via the broker.
pub struct Host {
    // Crate-visible so the ABI shim in `rt` can build one from the raw pointers
    // the host passed it. Not public: a module is handed a Host, it does not
    // make one.
    pub(crate) host_ctx: *mut c_void,
    pub(crate) host_call: HostCallFn,
}

/// Where a started elevation has got to.
#[derive(Debug, Clone)]
pub enum ElevateState {
    /// The operating system is asking the user, and nothing has run yet.
    Authorizing,
    /// It was authorized and the command is running.
    Running,
    /// It is over — well or badly.
    Done(Elevated),
}

/// What [`Host::elevate`] came back with.
///
/// `ran` distinguishes "the user refused" from "it ran and failed", which a bare
/// exit code cannot: a dismissed prompt and a command that exited non-zero are
/// different things to report.
#[derive(Debug, Clone)]
pub struct Elevated {
    /// Whether the command actually started with privileges.
    pub ran: bool,
    /// Its exit status, where the platform could report one.
    pub code: Option<i32>,
    /// A fixed word, so the module can act on it *and* say it in the user's
    /// language: `""` (ran cleanly), `"unavailable"`, `"refused"`, `"failed"`,
    /// `"error"`.
    pub reason: String,
    /// The English detail, for logs and as a fallback.
    pub message: String,
}

impl Elevated {
    /// It ran and exited cleanly.
    pub fn ok(&self) -> bool {
        self.ran && matches!(self.code, Some(0) | None)
    }
    /// Nothing on this machine can ask for privileges — no polkit, no graphical
    /// sudo. Worth telling the user, since the fix is theirs: install one, or
    /// start Limen as root.
    pub fn unavailable(&self) -> bool {
        self.reason == "unavailable"
    }
    /// The user was asked and said no.
    pub fn refused(&self) -> bool {
        self.reason == "refused"
    }
}

/// One way the user can sign: a key of theirs, as one of its user ids (see
/// [`Host::gpg_identities`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GpgIdentity {
    /// The key's fingerprint, 40 hex digits.
    pub fingerprint: String,
    /// "Name <email>".
    pub user_id: String,
    /// The one picked on Limen's OpenPGP page.
    pub default: bool,
}

/// A file signed with the user's OpenPGP key (see [`Host::gpg_sign_file`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpgSigned {
    /// Where the detached signature was written: the file's path with `.asc`.
    pub signature: String,
    /// The signing key's fingerprint, 40 hex digits.
    pub fingerprint: String,
    /// Whose it is: "Name <email>".
    pub user_id: String,
}

/// Who signed a file the team signed (see [`Host::verify_team_signature`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamSigner {
    /// The key's name in Limen's list: "CRC-BARRACUDA".
    pub name: String,
    /// The key's fingerprint, 40 hex digits.
    pub fingerprint: String,
    /// When the signature says it was made: seconds since 1970.
    pub signed_at: Option<u64>,
    /// A key the team no longer signs with; what it signed is still theirs.
    pub retired: bool,
}

impl Host {
    /// Call `method` on whichever module provides `capability`.
    pub fn call(
        &self,
        capability: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        let payload = json!({ "capability": capability, "method": method, "params": params });
        self.raw("host.call", payload)
    }

    /// Every capability currently provided by a loaded module. Use this to
    /// discover **optional** integrations — e.g. only show a "Make Report" button
    /// when a `report.*` provider is present.
    pub fn capabilities(&self) -> Vec<String> {
        self.raw("host.capabilities", Value::Null)
            .ok()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    /// Whether some loaded module provides `capability` (exact match).
    pub fn has_capability(&self, capability: &str) -> bool {
        self.capabilities().iter().any(|c| c == capability)
    }

    /// A secret from this module's compartment of Limen's vault: `Ok(None)`
    /// when there is none by that name. Needs the `secrets` permission. While
    /// the vault is locked (or not made yet) it waits: Limen asks the user for
    /// the password, and the call goes on once it is given. Turned down, this
    /// is an error with code [`rpc::VAULT_LOCKED`] (or [`rpc::VAULT_MISSING`]).
    pub fn secret_get(&self, name: &str) -> Result<Option<String>, RpcError> {
        let v = self.raw("host.secret_get", json!({ "name": name }))?;
        Ok(v.as_str().map(String::from))
    }

    /// Keep a secret in this module's compartment, replacing any of that name.
    pub fn secret_set(&self, name: &str, value: &str) -> Result<(), RpcError> {
        self.raw("host.secret_set", json!({ "name": name, "value": value })).map(|_| ())
    }

    /// Remove a secret; whether there was one.
    pub fn secret_delete(&self, name: &str) -> Result<bool, RpcError> {
        Ok(self.raw("host.secret_delete", json!({ "name": name }))?.as_bool().unwrap_or(false))
    }

    /// The names (never the values) in this module's compartment.
    pub fn secret_names(&self) -> Result<Vec<String>, RpcError> {
        Ok(serde_json::from_value(self.raw("host.secret_names", Value::Null)?).unwrap_or_default())
    }

    /// Emit a log line to the host console.
    pub fn log(&self, message: &str) {
        let _ = self.raw("host.log", Value::String(message.to_string()));
    }

    /// Ask the host to open something in the OS on the user's behalf. `target`
    /// is one of `"path"`, `"url"`, `"registry"`, or `"device_manager"`; `value`
    /// is the path / URL / registry key (ignored for `device_manager`).
    /// Best-effort — registry/device_manager are Windows-only.
    pub fn open(&self, target: &str, value: &str) {
        let _ = self.raw("host.open", json!({ "target": target, "value": value }));
    }

    /// This module's own directory on disk.
    ///
    /// A module that manages content of its own — a downloaded scanner, a rule
    /// set — keeps it under `tools/` in here. That subdirectory is deliberately
    /// excluded from the module's trust digest, so filling it does not revoke
    /// the module's approval; it is also removed with the module, and wiped when
    /// the module updates, so a new module version starts from a clean slate and
    /// can require a different tool version.
    pub fn module_dir(&self) -> Option<String> {
        self.raw("host.module_dir", Value::Null)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .filter(|s| !s.is_empty())
    }

    /// A folder of this module's own that outlives it being updated: what the
    /// user made or chose — rules of their own, a list, a saved layout.
    ///
    /// [`Host::module_dir`] is replaced whole when the module is updated, and
    /// its `tools/` with it; this is not. It is `state/modules/<name>` under
    /// Limen's own folder, so it travels with a portable Limen, and it is
    /// made if it is not there yet. Limen never reads what is in it and it is
    /// not part of what the user trusted: treat what is found there as input.
    /// `None` on a Limen from before there was one, or where it cannot be made.
    pub fn data_dir(&self) -> Option<String> {
        self.raw("host.data_dir", Value::Null)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .filter(|s| !s.is_empty())
    }

    /// Raise a desktop notification on the machine running Limen.
    ///
    /// For work the user is not watching — a long scan finishing, an install
    /// landing. `urgency` is `"low"`, `"normal"` or `"critical"`; anything else
    /// is treated as `"normal"`. Best-effort: a session with no notification
    /// daemon simply shows nothing, and that is not an error.
    pub fn notify(&self, title: &str, body: &str, urgency: &str) {
        let _ = self.raw(
            "host.notify",
            json!({ "title": title, "body": body, "urgency": urgency }),
        );
    }

    /// Run a command with administrator / root privileges, letting the operating
    /// system ask the user for them.
    ///
    /// Limen stays unprivileged — what is elevated is the command. Requires
    /// `elevate = true` under `[permissions]`; without it the host refuses,
    /// which is the point: a module cannot reach for root without having said so
    /// where the user can read it.
    ///
    /// **Blocks** until the command finishes, so call it from a worker thread
    /// rather than from a method that has to return a view.
    ///
    /// Pass absolute paths. Elevation replaces the environment with a minimal
    /// one, so anything resolved through `PATH` will not be found.
    pub fn elevate(&self, argv: &[&str], cwd: Option<&str>) -> Elevated {
        let mut params = json!({ "argv": argv });
        if let Some(d) = cwd {
            params["cwd"] = json!(d);
        }
        self.elevate_call(params)
    }

    /// Start an elevated command and return an id to poll with
    /// [`Host::elevate_status`], instead of waiting for it.
    ///
    /// For anything long: waiting blocks every other call this module makes,
    /// including the one that draws its own progress. The authorization prompt
    /// alone can sit there indefinitely — the user may be looking at a password
    /// dialog, or may have walked away.
    pub fn elevate_async(&self, argv: &[&str], cwd: Option<&str>) -> Option<u64> {
        let mut params = json!({ "argv": argv, "wait": false });
        if let Some(d) = cwd {
            params["cwd"] = json!(d);
        }
        self.raw("host.elevate", params)
            .ok()
            .and_then(|v| v.get("id").and_then(Value::as_u64))
    }

    /// Where a started elevation has got to.
    ///
    /// The distinction that matters is between *asking* and *running*: a caller
    /// showing "waiting for authorization" has to know when to stop, and the
    /// program's own output is a poor proxy — it can lag the prompt by seconds,
    /// leaving the message up long after the answer was given.
    pub fn elevate_state(&self, id: u64) -> ElevateState {
        let Ok(v) = self.raw("host.elevate_status", json!({ "id": id })) else {
            return ElevateState::Running;
        };
        if v.get("running").and_then(Value::as_bool).unwrap_or(false) {
            return match v.get("phase").and_then(Value::as_str) {
                Some("running") => ElevateState::Running,
                _ => ElevateState::Authorizing,
            };
        }
        ElevateState::Done(Self::elevated_from(&v))
    }

    /// Ask an elevation to stop.
    ///
    /// The host asks the supervisor, which is elevated and owns the command.
    /// Nothing is asked of the *user*: stopping never raises a second
    /// authorization prompt, whatever the answer here.
    ///
    /// `true` means the stop was delivered, not that the command is already
    /// gone — it takes a moment to die, and the next poll is what sees it end.
    /// `false` means there was nothing to deliver it to and it is still running,
    /// which the user should be told rather than shown a screen implying it
    /// stopped.
    pub fn elevate_stop(&self, id: u64) -> bool {
        self.raw("host.elevate_stop", json!({ "id": id }))
            .ok()
            .and_then(|v| v.get("stopped").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    /// Whether a started elevation has finished, and how it ended.
    ///
    /// `None` while it is still going. Prefer [`Host::elevate_state`] when the
    /// difference between waiting for the prompt and running matters.
    pub fn elevate_status(&self, id: u64) -> Option<Elevated> {
        match self.elevate_state(id) {
            ElevateState::Done(e) => Some(e),
            _ => None,
        }
    }

    fn elevated_from(v: &Value) -> Elevated {
        Elevated {
            ran: v.get("ran").and_then(Value::as_bool).unwrap_or(false),
            code: v.get("code").and_then(Value::as_i64).map(|c| c as i32),
            reason: v.get("reason").and_then(Value::as_str).unwrap_or("error").to_string(),
            message: v.get("message").and_then(Value::as_str).unwrap_or_default().to_string(),
        }
    }

    fn elevate_call(&self, params: Value) -> Elevated {
        match self.raw("host.elevate", params) {
            Ok(v) => Elevated {
                ran: v.get("ran").and_then(Value::as_bool).unwrap_or(false),
                code: v.get("code").and_then(Value::as_i64).map(|c| c as i32),
                reason: v
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("error")
                    .to_string(),
                message: v
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            },
            // The host refused, most likely because the permission is missing.
            Err(e) => Elevated {
                ran: false,
                code: None,
                reason: "error".into(),
                message: e.to_string(),
            },
        }
    }

    /// Whether this machine can ask the user for privileges at all, and how.
    ///
    /// Ask before offering an action that needs elevation: a machine with
    /// neither polkit nor a graphical sudo can do nothing, and the user should
    /// hear that up front rather than after the attempt.
    pub fn can_elevate(&self) -> (bool, String) {
        match self.raw("host.can_elevate", Value::Null) {
            Ok(v) => (
                v.get("available").and_then(Value::as_bool).unwrap_or(false),
                v.get("how").and_then(Value::as_str).unwrap_or("").to_string(),
            ),
            Err(_) => (false, String::new()),
        }
    }

    /// Show a native "open file" dialog on the host; returns the chosen path, or
    /// `None` if the user cancelled.
    pub fn pick_file(&self) -> Option<String> {
        self.raw("host.pick_file", Value::Null)
            .ok()
            .and_then(|v| v.get("path").and_then(|p| p.as_str()).map(String::from))
    }

    /// Ask the user for a **folder**, and hand back what they chose.
    ///
    /// The counterpart of [`Host::pick_file`]. A module that works on
    /// directories — a search given places to look, a scan given a tree —
    /// would otherwise have to ask for a file and take its parent, which means
    /// telling somebody to pick something they do not mean.
    ///
    /// `None` when the dialog was cancelled, which is an answer rather than a
    /// failure: it means "not that one, then".
    pub fn pick_dir(&self) -> Option<String> {
        self.raw("host.pick_dir", Value::Null)
            .ok()
            .and_then(|v| v.get("path").and_then(|p| p.as_str()).map(String::from))
    }

    /// Show a native "save as" dialog on the host, opening on `suggested` as the
    /// file name; returns the chosen path, or `None` if the user cancelled.
    ///
    /// Where a file the module produces should land is the user's to say, in the
    /// file manager they already know — not a directory the module picked for
    /// them. `None` also covers a machine with no dialog to show (a headless
    /// host, a Linux box without zenity), so a caller that has somewhere
    /// sensible to fall back to should say so rather than treat it as a refusal.
    pub fn save_file(&self, suggested: &str) -> Option<String> {
        self.raw("host.save_file", json!({ "name": suggested }))
            .ok()
            .and_then(|v| v.get("path").and_then(|p| p.as_str()).map(String::from))
    }

    /// What the user can sign as: each of their OpenPGP keys that can sign,
    /// as each of its user ids — to offer them the choice where they sign,
    /// and for a document to name its signer before it is signed. The one
    /// picked on Limen's OpenPGP page is marked [`GpgIdentity::default`].
    /// Nothing is signed and the user is asked nothing. Empty when GnuPG has
    /// no key of theirs. Needs the `gpg` permission; an error (no GnuPG) has a
    /// message for the user to read.
    pub fn gpg_identities(&self) -> Result<Vec<GpgIdentity>, RpcError> {
        let v = self.raw("host.gpg_identities", json!({}))?;
        let list = v.get("identities").and_then(|x| x.as_array()).cloned().unwrap_or_default();
        Ok(list
            .iter()
            .map(|id| GpgIdentity {
                fingerprint: id.get("fingerprint").and_then(|x| x.as_str()).unwrap_or_default().to_string(),
                user_id: id.get("user_id").and_then(|x| x.as_str()).unwrap_or_default().to_string(),
                default: id.get("default").and_then(|x| x.as_bool()).unwrap_or(false),
            })
            .collect())
    }

    /// Have the file at `path` signed with the user's own OpenPGP key: a
    /// detached, armored signature written beside it as `<path>.asc`. Needs
    /// the `gpg` permission, and `path` has to be one [`Host::save_file`] gave
    /// this module in this session — a file the user chose the place of.
    ///
    /// `who`: one of [`Host::gpg_identities`] — the key and the user id to
    /// sign as. None: the one picked on Limen's OpenPGP page. The key stays
    /// with the user's GnuPG, which may ask them for its passphrase or PIN.
    /// The error's message is for the user to read: no GnuPG, no key chosen,
    /// the passphrase turned down.
    pub fn gpg_sign_file(&self, path: &str, who: Option<&GpgIdentity>) -> Result<GpgSigned, RpcError> {
        let params = match who {
            Some(id) => json!({ "path": path, "fingerprint": id.fingerprint, "user_id": id.user_id }),
            None => json!({ "path": path }),
        };
        let v = self.raw("host.gpg_sign_file", params)?;
        let text = |key: &str| v.get(key).and_then(|x| x.as_str()).unwrap_or_default().to_string();
        Ok(GpgSigned { signature: text("signature"), fingerprint: text("fingerprint"), user_id: text("user_id") })
    }

    /// Whether the file at `path` was signed by the team: `signature` is the
    /// path of its detached OpenPGP signature (armored or binary), and it is
    /// checked against the team's keys built into Limen — the ones its OpenPGP
    /// page lists. For data a module fetches for itself — rules, lists — to
    /// be checked before it is used. Needs no permission; the user is asked
    /// nothing.
    ///
    /// `Ok`: the team's, and by which key. `Err`: not the team's — unsigned, a
    /// stranger's key, a signature of other bytes — or a file that could not
    /// be read; the message says which, for the user to read. On a Limen that
    /// predates this call the error's code is [`rpc::METHOD_NOT_FOUND`].
    pub fn verify_team_signature(&self, path: &str, signature: &str) -> Result<TeamSigner, RpcError> {
        let v = self.raw("host.verify_team_signature", json!({ "path": path, "signature": signature }))?;
        let text = |key: &str| v.get(key).and_then(|x| x.as_str()).unwrap_or_default().to_string();
        if text("verdict") != "valid" {
            return Err(RpcError::new(rpc::INVALID_REQUEST, text("reason")));
        }
        Ok(TeamSigner {
            name: text("name"),
            fingerprint: text("fingerprint"),
            signed_at: v.get("signed_at").and_then(|x| x.as_u64()),
            retired: v.get("retired").and_then(|x| x.as_bool()).unwrap_or(false),
        })
    }

    /// The user's active UI language code (e.g. `"en"`, `"uk"`). Query this while
    /// building a view and translate your own strings (see [`Catalog`]) so the
    /// module's screens match the rest of the app. Defaults to `"en"`.
    pub fn locale(&self) -> String {
        self.raw("host.locale", Value::Null)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "en".to_string())
    }

    fn raw(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let params_bytes = serde_json::to_vec(&params).unwrap_or_default();
        let mut captured: Option<(i32, Vec<u8>)> = None;
        unsafe {
            (self.host_call)(
                self.host_ctx,
                method.as_ptr(),
                method.len(),
                params_bytes.as_ptr(),
                params_bytes.len(),
                sink,
                (&mut captured as *mut Option<(i32, Vec<u8>)>) as *mut c_void,
            );
        }
        match captured {
            Some((0, bytes)) => serde_json::from_slice(&bytes)
                .map_err(|e| RpcError::new(rpc::INTERNAL_ERROR, format!("decode host result: {e}"))),
            Some((_, bytes)) => Err(serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| RpcError::new(rpc::INTERNAL_ERROR, "host error"))),
            None => Err(RpcError::new(rpc::INTERNAL_ERROR, "host produced no result")),
        }
    }
}

unsafe extern "C" fn sink(ctx: *mut c_void, is_error: i32, ptr: *const u8, len: usize) { unsafe {
    let out = &mut *(ctx as *mut Option<(i32, Vec<u8>)>);
    let bytes = if ptr.is_null() || len == 0 {
        Vec::new()
    } else {
        std::slice::from_raw_parts(ptr, len).to_vec()
    };
    *out = Some((is_error, bytes));
}}

"""Limen Python SDK.

Write a module by declaring handlers — the SDK runs the JSON-RPC stdio loop,
answers the host's lifecycle methods, serves your UI, brokers calls to other
modules, and delivers events.

    from limen_sdk import Module, Window, Label, Text, Button

    m = Module("greeter", capabilities=["demo.greet"])

    @m.method("hi")
    def hi(params, host):
        return {"message": f"hi {params.get('name', 'there')}"}

    @m.ui
    def ui():
        return Window("Greeter", [
            Text("name", label="Name"),
            Button("Say hi", calls="hi", primary=True),
        ])

    m.run()

The SDK is injected by the host (on PYTHONPATH); modules never vendor it.
"""
import json
import os
import sys

__all__ = [
    "Module", "Host",
    "Window", "Label", "Text", "Select", "Button", "Row", "Separator", "Table",
]


# --------------------------------------------------------------------------- #
# UI builder — constructs the declarative view spec the GUI core renders.
# --------------------------------------------------------------------------- #

class Widget:
    """Base class for view widgets. Subclasses build the JSON `to_spec()` the host
    renders — with its shared animated styling, so a module's UI animates like the
    host's chrome."""

    def to_spec(self):
        raise NotImplementedError


class Label(Widget):
    """A text label. `style` is one of "normal", "heading", "strong", "weak",
    "mono"."""

    def __init__(self, text, style="normal"):
        self.text, self.style = text, style

    def to_spec(self):
        return {"kind": "label", "text": self.text, "style": self.style}


class Text(Widget):
    """A text input keyed by `id` (its value comes back in the method params).
    `multiline` makes it a box, `password` masks it. Single-line fields get an
    animated focus border on the host.

    `locked_by` names a Checkbox on the same screen: while it is ticked, this
    field is read-only — "get the address from DHCP" over the address box. The
    host locks and frees it as the box is clicked, without calling the module."""

    def __init__(self, id, label="", placeholder="", multiline=False, default="", password=False,
                 locked_by=""):
        self.id, self.label = id, label
        self.placeholder, self.multiline, self.default = placeholder, multiline, default
        self.password = password
        self.locked_by = locked_by

    def to_spec(self):
        spec = {
            "kind": "text", "id": self.id, "label": self.label,
            "placeholder": self.placeholder, "multiline": self.multiline,
            "default": self.default, "password": self.password,
        }
        if self.locked_by:
            spec["locked_by"] = self.locked_by
        return spec


class File(Widget):
    """A filesystem path input keyed by `id` (the chosen path comes back in the
    method params, exactly like `Text`).

    The user can type a path, drag a file or folder onto the field, or press
    Browse for the OS picker. `accepts` is "file", "dir", or "file|dir" for
    either; a dual field shows two Browse buttons, since no OS offers a dialog
    that picks either — label the second with `browse_dir`. `browse` and
    `browse_dir` live here rather than in the host so a module can translate them
    alongside the rest of its view."""

    def __init__(self, id, label="", placeholder="", default="", accepts="file",
                 browse="", browse_dir="", directory=False):
        self.id, self.label, self.placeholder = id, label, placeholder
        self.default, self.browse, self.browse_dir = default, browse, browse_dir
        # `directory=True` is the older spelling of `accepts="dir"`.
        self.accepts = "dir" if directory else accepts

    def to_spec(self):
        return {
            "kind": "file", "id": self.id, "label": self.label,
            "placeholder": self.placeholder, "default": self.default,
            "accepts": self.accepts, "browse": self.browse,
            "browse_dir": self.browse_dir,
        }


class Select(Widget):
    """A dropdown keyed by `id`; `options` are the choices and the selection comes
    back in the method params."""

    def __init__(self, id, options, label="", default=""):
        self.id, self.options, self.label, self.default = id, options, label, default

    def to_spec(self):
        return {
            "kind": "select", "id": self.id, "label": self.label,
            "options": list(self.options), "default": self.default,
        }


class Checkbox(Widget):
    """An on/off checkbox keyed by `id`; its boolean state comes back in the
    method params. Unchecked unless `default=True`.

    `on_change` names a method of THIS module to call the moment the box is
    ticked or cleared, with its new state under `id` (and `args` merged in) —
    for a screen where something else depends on the box. Answer cheaply."""

    def __init__(self, id, label="", default=False, on_change=None, args=None):
        self.id, self.label, self.default = id, label, default
        self.on_change, self.args = on_change, args

    def to_spec(self):
        spec = {"kind": "checkbox", "id": self.id, "label": self.label,
                "default": bool(self.default)}
        if self.on_change:
            spec["on_change"] = {"capability": _CURRENT_CAPABILITY[0],
                                 "method": self.on_change, "args": self.args or {}}
        return spec


class Button(Widget):
    """A button. `calls` names a method on THIS module; the SDK fills in the
    capability. Use `capability=`/`method=` to target another module instead.
    `primary=True` is the filled accent button and `danger=True` the red one for
    an action that destroys something; otherwise an outline button. Both
    animate on hover/press on the host.

    `needs` names an OPTIONAL capability (or a list of them) the button cannot
    work without — one from `[optional.capabilities]` in limen.toml. Show the
    button whether or not it is loaded: while it is not, the host draws the
    button as an offer, and pressing it asks the user to install the module
    named in `[optional.dependencies]`, then calls the method as usual."""

    def __init__(self, text, calls=None, capability=None, method=None, primary=False,
                 danger=False,
                 enabled=True, args=None, open_in_tab=False, needs=None):
        self.text = text
        self.calls = calls
        self.capability = capability
        self.method = method
        self.primary, self.danger = primary, danger
        self.enabled = enabled
        self.args = args
        self.open_in_tab = open_in_tab
        self.needs = [needs] if isinstance(needs, str) else list(needs or [])

    def _spec(self, own_capability):
        cap = self.capability or own_capability
        meth = self.method or self.calls
        spec = {
            "kind": "button", "text": self.text,
            "style": "danger" if self.danger else ("primary" if self.primary else "default"),
            "enabled": self.enabled,
            "action": {"capability": cap, "method": meth},
        }
        if self.args:
            spec["args"] = self.args
        if self.open_in_tab:
            spec["open_in_tab"] = True
        if self.needs:
            spec["needs"] = self.needs
        return spec

    # to_spec needs the owning capability; provided during serialization.
    def to_spec(self):
        return self._spec(_CURRENT_CAPABILITY[0])


class Separator(Widget):
    """A horizontal divider."""

    def to_spec(self):
        return {"kind": "separator"}


class Row(Widget):
    """A horizontal group of widgets, laid out left to right."""

    def __init__(self, children):
        self.children = children

    def to_spec(self):
        return {"kind": "row", "children": [c.to_spec() for c in self.children]}


class Sidebar(Widget):
    """A list of sections down the left, and the open section beside it.

    `items` is a list of `(key, text)` pairs, or `(key, text, True)` for a
    section drawn quieter because it has nothing to show yet — or a dict,
    `{"key", "text", "muted", "needs"}`, where `needs` names optional
    capabilities the entry cannot work without, as a Button's does: while one
    is not loaded the entry is drawn as an offer and picking it offers the
    module first. Picking one calls
    `calls` (a method on THIS module) with the item's `key` merged into `args`;
    answer with the same sidebar, that item `selected`, and that section as
    `body`, and only the section changes on screen.

    The user can fold the list away. That is the host's alone - no call is
    made - and it is remembered by `id`, so it stays folded across sections.
    """

    def __init__(self, id, items, selected="", calls=None, capability=None,
                 method=None, args=None, body=None):
        self.id = id
        self.items = items
        self.selected = selected
        self.calls = calls
        self.capability = capability
        self.method = method
        self.args = args
        self.body = body or []

    def to_spec(self):
        items = []
        for it in self.items:
            if isinstance(it, dict):
                item = {"key": str(it["key"]), "text": str(it["text"]),
                        "muted": bool(it.get("muted"))}
                needs = it.get("needs") or []
                if needs:
                    item["needs"] = [needs] if isinstance(needs, str) else list(needs)
                items.append(item)
                continue
            key, text = it[0], it[1]
            muted = bool(it[2]) if len(it) > 2 else False
            items.append({"key": str(key), "text": str(text), "muted": muted})
        spec = {
            "kind": "sidebar",
            "id": self.id,
            "items": items,
            "selected": self.selected,
            "action": {"capability": self.capability or _CURRENT_CAPABILITY[0],
                       "method": self.method or self.calls},
            "body": [w.to_spec() for w in self.body],
        }
        if self.args:
            spec["args"] = self.args
        return spec


class Terminal(Widget):
    """A terminal: the transcript so far and a prompt to type at, in one box,
    as an SSH session is.

    `lines` is what has been run and printed, oldest first; `prompt` is written
    before the line being typed. Enter calls `calls` (a method on THIS module)
    with the typed line under `id`, and the line empties — answer with `lines`
    grown, and `busy=True` while the command runs, which hides the prompt until
    it is done. `rows` is its height in lines — or `fill=True`, the height left
    down to the bottom of the window. Ctrl+ and Ctrl- size its text.
    """

    def __init__(self, id, lines="", prompt="", calls=None, capability=None,
                 method=None, args=None, rows=20, busy=False, fill=False):
        self.id, self.lines, self.prompt = id, lines, prompt
        self.calls, self.capability, self.method, self.args = calls, capability, method, args
        self.rows, self.busy, self.fill = rows, busy, fill

    def to_spec(self):
        action = {"capability": self.capability or _CURRENT_CAPABILITY[0],
                  "method": self.method or self.calls}
        if self.args:
            action["args"] = self.args
        return {"kind": "terminal", "id": self.id, "lines": self.lines,
                "prompt": self.prompt, "on_submit": action, "rows": self.rows,
                "busy": self.busy, "fill": self.fill}


class Commander(Widget):
    """Two file panes side by side, as Midnight Commander has them.

    `left` and `right` are dicts: `{"title", "path", "up", "busy", "error",
    "select", "entries": [{"name", "dir", "size", "modified"}]}` — `up` offers
    `..`; `select` names the entry the cursor starts on when the path changes
    (the folder just come up out of).
    Limen keeps the cursor, the marks and the active pane; what is asked comes
    to `calls` (a method on THIS module) with `op` (`open`, `up`, `refresh`,
    `copy`, `delete`), `pane` ("left"/"right"), `path` and `names` — copy and
    delete only after Limen's confirmation window. `status` is a line under the
    panes; `fill=True` takes the height left down to the bottom of the window.
    """

    def __init__(self, id, left, right, calls=None, capability=None, method=None,
                 args=None, status="", rows=20, fill=False):
        self.id, self.left, self.right = id, left, right
        self.calls, self.capability, self.method, self.args = calls, capability, method, args
        self.status, self.rows, self.fill = status, rows, fill

    def to_spec(self):
        action = {"capability": self.capability or _CURRENT_CAPABILITY[0],
                  "method": self.method or self.calls}
        if self.args:
            action["args"] = self.args
        return {"kind": "commander", "id": self.id, "left": self.left,
                "right": self.right, "on_action": action, "status": self.status,
                "rows": self.rows, "fill": self.fill}


class MenuItem:
    """A row right-click menu entry.

    Leaf: pass `capability` + `method` — chosen, it invokes that method with the
    activated row's id as the `id` param (plus any `args`). Submenu: pass
    `children` (a list of MenuItems); its own action is then ignored.
    """

    def __init__(self, label, capability=None, method=None, args=None,
                 open_in_tab=False, children=None):
        self.label = label
        self.capability = capability
        self.method = method
        self.args = args
        self.open_in_tab = open_in_tab
        self.children = children

    def to_spec(self):
        spec = {"label": str(self.label)}
        if self.children:
            spec["children"] = [c.to_spec() for c in self.children]
        elif self.capability is not None and self.method is not None:
            spec["action"] = {"capability": self.capability, "method": self.method}
        if self.args:
            spec["args"] = self.args
        if self.open_in_tab:
            spec["open_in_tab"] = True
        return spec


class Table(Widget):
    """A table with a header row (`columns`) and string cells (`rows`).

    Rows become interactive when `row_ids` is given together with `menu` and/or
    `on_activate`: right-click shows the `menu` (a list of `MenuItem`), and
    double-click runs `on_activate` — a `(capability, method)` tuple whose
    returned view opens in a new tab. The activated row's id is sent as `id`.
    """

    def __init__(self, columns, rows, row_ids=None, menu=None, on_activate=None,
                 row_menus=None):
        self.columns, self.rows = columns, rows
        self.row_ids = row_ids
        self.menu = menu
        self.on_activate = on_activate
        # Optional per-row menus (parallel to rows); a non-empty entry overrides
        # `menu` for that row.
        self.row_menus = row_menus

    def to_spec(self):
        spec = {
            "kind": "table",
            "columns": [str(c) for c in self.columns],
            "rows": [[str(c) for c in row] for row in self.rows],
        }
        if self.row_ids is not None:
            spec["row_ids"] = [str(i) for i in self.row_ids]
        if self.menu:
            spec["menu"] = [mi.to_spec() for mi in self.menu]
        if self.row_menus:
            spec["row_menus"] = [[mi.to_spec() for mi in m] for m in self.row_menus]
        if self.on_activate is not None:
            cap, method = self.on_activate
            spec["on_activate"] = {
                "action": {"capability": cap, "method": method},
                "open_in_tab": True,
            }
        return spec


class Chart(Widget):
    """A horizontal bar chart: `data` is a list of (label, value) pairs, drawn
    as bars scaled to the largest value, under an optional `title`."""

    def __init__(self, title, data):
        self.title, self.data = title, data

    def to_spec(self):
        return {
            "kind": "chart",
            "title": str(self.title),
            "data": [{"label": str(label), "value": float(value)} for (label, value) in self.data],
        }


class Donut(Widget):
    """The shares of one whole: `data` is a list of (label, value) pairs, or of
    (label, value, kind) triples where `kind` gives the slice a colour that
    means the same thing everywhere else in Limen — "critical", "high",
    "medium", "low", "ok", "info".

    `centre` is what goes in the hole; left out, it is the total the slices add
    up to. Use it for a handful of parts, not eight, and not for parts of nearly
    equal size: two slices a degree apart cannot be told apart by eye, where two
    bars can.
    """

    def __init__(self, title, data, centre=""):
        self.title, self.data, self.centre = title, data, centre

    def to_spec(self):
        slices = []
        for part in self.data:
            label, value = part[0], part[1]
            kind = part[2] if len(part) > 2 else ""
            slices.append(
                {"label": str(label), "value": float(value), "kind": str(kind)}
            )
        spec = {"kind": "donut", "title": str(self.title), "data": slices}
        if self.centre:
            spec["centre"] = str(self.centre)
        return spec


class DiagramNode:
    """One circle on a `Diagram`.

    `id` is what edges name it by; `label` is drawn under it, `detail` is the
    quieter second line, and `kind` decides its colour — "router", "server",
    "switch", "self", or anything else for the neutral one. `info` is a list of
    (name, value) pairs shown on the card when the pointer is on the circle:
    everything that does not fit beside a dot goes there.
    """

    def __init__(self, id, label, kind="", detail="", info=None):
        self.id, self.label = id, label
        self.kind, self.detail = kind, detail
        self.info = info or []

    def to_spec(self):
        return {
            "id": str(self.id),
            "label": str(self.label),
            "kind": str(self.kind),
            "detail": str(self.detail),
            "info": [{"name": str(n), "value": str(v)} for (n, v) in self.info],
        }


class Diagram(Widget):
    """Circles and the lines between them: what is connected to what.

    `nodes` is a list of `DiagramNode`; `edges` is a list of (from, to) pairs or
    (from, to, dashed) triples naming node ids, where `dashed` marks a link that
    was inferred rather than observed. The host lays it out, draws it and answers
    the pointer, so a module hands over what it knows and nothing about where it
    goes on the page.

    With `fill`, the map takes all the height left over and whatever follows it
    is pinned to the bottom of the window. With `on_activate` — a
    `(capability, method)` tuple — double-clicking a circle opens that node in a
    tab of its own, with its id sent as `id`, exactly as a table's rows do.
    """

    def __init__(self, title, nodes, edges, fill=False, on_activate=None):
        self.title, self.nodes, self.edges = title, nodes, edges
        self.fill = fill
        self.on_activate = on_activate

    def to_spec(self):
        edges = []
        for e in self.edges:
            edges.append(
                {
                    "from": str(e[0]),
                    "to": str(e[1]),
                    "dashed": bool(e[2]) if len(e) > 2 else False,
                }
            )
        spec = {
            "kind": "diagram",
            "title": str(self.title),
            "nodes": [n.to_spec() for n in self.nodes],
            "edges": edges,
        }
        if self.fill:
            spec["fill"] = True
        if self.on_activate is not None:
            cap, method = self.on_activate
            spec["on_activate"] = {
                "action": {"capability": cap, "method": method},
                "open_in_tab": True,
            }
        return spec


class Window:
    """Top-level view: a title and a list of widgets."""

    def __init__(self, title, widgets):
        self.title, self.widgets = title, widgets

    def to_spec(self):
        return {"title": self.title, "widgets": [w.to_spec() for w in self.widgets]}


# The capability a Button defaults to (set while serializing a module's view).
_CURRENT_CAPABILITY = [""]


# --------------------------------------------------------------------------- #
# Host bridge — call other modules, emit/subscribe events, log.
# --------------------------------------------------------------------------- #

# Limen's vault answers with these when it stayed shut: locked, or not made.
VAULT_LOCKED = -32006
VAULT_MISSING = -32007


class VaultLocked(RuntimeError):
    """Limen's vault stayed locked, or none was made. A call that finds it shut
    waits while Limen asks the user for the password, and goes on once it is
    given; this is raised only when they turn that down (or do not answer in
    time). A RuntimeError, so code that catches those still does."""


class Host:
    def __init__(self, module):
        self._m = module

    def call(self, capability, method, params=None):
        """Invoke a method on whichever module provides `capability`, and block
        for the result (routed by the broker)."""
        return self._m._request(
            "host.call",
            {"capability": capability, "method": method, "params": params or {}},
        )

    def emit(self, topic, payload=None):
        """Fire an event to every subscriber of `topic` (fire-and-forget)."""
        return self._m._request("host.emit", {"topic": topic, "payload": payload})

    def subscribe(self, topic):
        """Subscribe this module to `topic`. Usually done via @m.on(topic)."""
        return self._m._request(
            "host.subscribe", {"subscriber": self._m.name, "topic": topic}
        )

    def about(self):
        """Info about the host environment: os, arch, family, hostname,
        limen_version, base_dir (where Limen runs from)."""
        return self._m._request("host.about", {})

    def capabilities(self):
        """Every capability currently provided by a loaded module. Use this to
        discover OPTIONAL integrations — e.g. only show a feature when another
        module (a `report.*` provider, say) is present."""
        return self._m._request("host.capabilities", None) or []

    def has_capability(self, capability):
        """Whether some loaded module provides `capability` (exact match)."""
        return capability in self.capabilities()

    def open(self, target, value=""):
        """Ask the host to open something in the OS on the user's behalf:
        `target` is "path" | "url" | "registry" | "device_manager"; `value` is
        the path / URL / registry key (ignored for device_manager). Best-effort;
        registry and device_manager are Windows-only."""
        self._m._request("host.open", {"target": target, "value": value})

    def module_dir(self):
        """This module's own directory on disk. Content the module fetches for
        itself belongs under `tools/` in here: that subdirectory is excluded from
        the module's trust digest, is removed with the module, and is wiped when
        the module updates."""
        r = self._m._request("host.module_dir", None)
        return r if isinstance(r, str) and r else None

    def notify(self, title, body="", urgency="normal"):
        """Raise a desktop notification on the machine running Limen — for work
        the user is not watching, like a long scan finishing. `urgency` is
        "low" | "normal" | "critical". Best-effort: a session with no
        notification daemon shows nothing, which is not an error."""
        self._m._request("host.notify",
                         {"title": str(title), "body": str(body), "urgency": urgency})

    def pick_file(self):
        """Show a native 'open file' dialog on the host; returns the chosen path,
        or None if the user cancelled."""
        r = self._m._request("host.pick_file", None)
        return r.get("path") if isinstance(r, dict) else None

    def save_file(self, suggested=""):
        """Show a native 'save as' dialog on the host, opening on `suggested` as
        the file name; returns the chosen path, or None if the user cancelled.

        Where a file the module produces should land is the user's to say, in the
        file manager they already know — not a directory the module picked for
        them. None also covers a machine with no dialog to show, so a caller with
        somewhere sensible to fall back to should say so rather than treat it as
        a refusal."""
        r = self._m._request("host.save_file", {"name": str(suggested)})
        return r.get("path") if isinstance(r, dict) else None

    def locale(self):
        """The UI language the host is in — "en", "uk", …

        Asked of the host rather than of the environment, because the language is
        the application's setting and can change while the module is running: a
        module that read it once at start would keep answering in the language
        the app was opened in.
        """
        r = self._m._request("host.locale", None)
        return r if isinstance(r, str) and r else "en"

    def log(self, message):
        self._m._request("host.log", str(message))

    # Limen's vault: this module's own compartment. Needs the `secrets`
    # permission. While the vault is locked (or not made yet) these wait: Limen
    # asks the user for the password and the call goes on once it is given.
    # Turned down, they raise VaultLocked.

    def secret_get(self, name):
        """A secret by name, or None when there is none."""
        return self._m._request("host.secret_get", {"name": str(name)})

    def secret_set(self, name, value):
        """Keep a secret, replacing any of that name."""
        self._m._request("host.secret_set", {"name": str(name), "value": str(value)})

    def secret_delete(self, name):
        """Remove a secret; whether there was one."""
        return bool(self._m._request("host.secret_delete", {"name": str(name)}))

    def secret_names(self):
        """The names (never the values) in this module's compartment."""
        return self._m._request("host.secret_names", None) or []

    def gpg_identities(self):
        """What the user can sign as: each of their OpenPGP keys that can sign,
        as each of its user ids — a list of {"fingerprint": ..., "user_id":
        "Name <email>", "default": bool}, `default` marking the one picked on
        Limen's OpenPGP page. For offering the choice where they sign, and for
        a document to name its signer before it is signed. Nothing is signed
        and the user is asked nothing; empty when GnuPG has no key of theirs.
        Needs the `gpg` permission. Raises RuntimeError with words for the
        user (no GnuPG)."""
        answer = self._m._request("host.gpg_identities", {}) or {}
        return answer.get("identities") or []

    def gpg_sign_file(self, path, identity=None):
        """Have the file at `path` signed with the user's own OpenPGP key: a
        detached, armored signature written beside it as `<path>.asc`.

        Needs the `gpg` permission, and `path` has to be one `save_file` gave
        this module in this session — a file the user chose the place of.

        `identity`: one of `gpg_identities()` — the key and the user id to sign
        as. None: the one picked on Limen's OpenPGP page. The key stays with
        the user's GnuPG, which may ask them for its passphrase or PIN.

        Returns {"signature": path, "fingerprint": ..., "user_id": ...}.
        Raises RuntimeError with words for the user: no GnuPG, no key chosen,
        the passphrase turned down."""
        params = {"path": str(path)}
        if identity:
            params["fingerprint"] = identity["fingerprint"]
            params["user_id"] = identity["user_id"]
        return self._m._request("host.gpg_sign_file", params)

    def data_dir(self):
        """A folder of this module's own that outlives it being updated: what
        the user made or chose. The module's own directory is replaced whole on
        an update; this — `state/modules/<name>` under Limen's folder — is not.
        Made if it is not there yet. Limen never reads what is in it: treat
        what is found there as input. None where there is none."""
        try:
            return self._m._request("host.data_dir", None) or None
        except Exception:
            return None

    def verify_team_signature(self, path, signature):
        """Whether the file at `path` was signed by the team: `signature` is
        the path of its detached OpenPGP signature (armored or binary), checked
        against the team's keys built into Limen. For data a module fetches for
        itself — rules, lists — to be checked before it is used. Needs no
        permission; the user is asked nothing.

        Returns {"verdict": "valid", "name": ..., "fingerprint": ...,
        "signed_at": seconds or None, "retired": bool} when it is the team's;
        otherwise {"verdict": "unsigned" | "unknown_signer" | "bad",
        "reason": ...}. Raises RuntimeError when a file cannot be read."""
        return self._m._request("host.verify_team_signature",
                                {"path": str(path), "signature": str(signature)})


# --------------------------------------------------------------------------- #
# Catalog — per-language strings, the same contract as the Rust SDK's.
# --------------------------------------------------------------------------- #

class Catalog:
    """A module's per-language string tables, loaded from TOML.

    Usage mirrors `limen_sdk_rust::Catalog`: build it from `(code, path)` pairs
    with the **first** as the fallback language, then `tr(lang, key)`.

        CAT = Catalog.from_dir(os.path.dirname(__file__), ("en", "uk"))
        lang = host.locale()
        CAT.tr(lang, "ui.scan")

    Keys are the TOML path flattened with dots, so `[ui] scan = "Scan"` is
    `ui.scan`. A key with no translation falls back to the default language and
    then to the key itself — which renders as `ui.scan` on screen, loudly enough
    to be noticed and harmlessly enough not to crash.
    """

    def __init__(self, entries):
        # entries: [(code, toml_source_text), ...], first is the fallback.
        self._langs = {code: _flatten_toml(src) for code, src in entries}
        self._default = entries[0][0] if entries else "en"

    @classmethod
    def from_dir(cls, directory, codes, subdir="locales"):
        """Load `<directory>/<subdir>/<code>.toml` for each code.

        A missing file is an empty table rather than an error: a half-translated
        module should still run, in the half it has.
        """
        entries = []
        for code in codes:
            path = os.path.join(directory, subdir, code + ".toml")
            try:
                with open(path, "r", encoding="utf-8") as fh:
                    entries.append((code, fh.read()))
            except OSError:
                entries.append((code, ""))
        return cls(entries)

    def tr(self, lang, key, **args):
        """Translate `key` for `lang`, falling back to the default then the key.

        `lang` may be a full locale ("uk_UA"); only the leading code is used.
        Named `{placeholders}` are filled from `args`, and a string whose
        placeholders do not match what was passed is returned unformatted rather
        than raising — a translation is data, and bad data must not take the
        module down.
        """
        short = (lang or "")[:2]
        table = self._langs.get(short) or self._langs.get(lang) or {}
        text = table.get(key)
        if text is None:
            text = self._langs.get(self._default, {}).get(key)
        if text is None:
            return key
        if not args:
            return text
        try:
            return text.format(**args)
        except (KeyError, IndexError, ValueError):
            return text


def _flatten_toml(src):
    """Flatten a TOML document to `a.b.c` -> value for every string leaf.

    Parsed with `tomllib` where the interpreter has it (3.11+), and by a small
    reader otherwise — the host bundles its own Python, but a module may be run
    by whatever is on the machine, and a catalog is not worth a dependency.
    """
    if not src.strip():
        return {}
    try:
        import tomllib
        return _walk_toml(tomllib.loads(src))
    except ImportError:
        pass
    except Exception:
        return {}
    return _mini_toml(src)


def _walk_toml(value, prefix=""):
    out = {}
    if isinstance(value, dict):
        for k, v in value.items():
            key = k if not prefix else prefix + "." + k
            out.update(_walk_toml(v, key))
    elif isinstance(value, str):
        out[prefix] = value
    return out


def _mini_toml(src):
    """Enough TOML for a string table: `[section]` headers and `key = "value"`.

    Only reached on a pre-3.11 interpreter. Anything it cannot read is skipped,
    which costs that line rather than the catalog.
    """
    out, section = {}, ""
    for raw in src.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1].strip()
            continue
        if "=" not in line:
            continue
        key, _, value = line.partition("=")
        key, value = key.strip(), value.strip()
        if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
            value = value[1:-1]
        else:
            continue  # not a string leaf
        out[(section + "." + key) if section else key] = (
            value.replace("\\n", "\n").replace('\\"', '"'))
    return out


# --------------------------------------------------------------------------- #
# Module — the loop.
# --------------------------------------------------------------------------- #

class Module:
    def __init__(self, name, capabilities):
        self.name = name
        self.capabilities = list(capabilities)
        self.host = Host(self)
        self._methods = {}      # method name -> fn(params, host)
        self._events = {}       # topic -> fn(payload, host)
        self._ui = None         # fn() -> Window/spec
        self._next_id = 0

    # ---- registration ----------------------------------------------------- #

    def method(self, name):
        def deco(fn):
            self._methods[name] = fn
            return fn
        return deco

    def on(self, topic):
        """Register an event handler; subscribes on startup."""
        def deco(fn):
            self._events[topic] = fn
            return fn
        return deco

    def ui(self, fn):
        self._ui = fn
        return fn

    # ---- io --------------------------------------------------------------- #

    def _send(self, obj):
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()

    def _request(self, method, params):
        """Send a request to the host and block for its response — while waiting,
        still dispatch any inbound frames (events / re-entrant calls) so nothing
        deadlocks."""
        self._next_id += 1
        rid = self._next_id
        self._send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
        while True:
            msg = self._read()
            if msg is None:
                raise RuntimeError("host closed the connection")
            if "method" not in msg and msg.get("id") == rid:
                if msg.get("error"):
                    err = msg["error"]
                    if err.get("code") in (VAULT_LOCKED, VAULT_MISSING):
                        raise VaultLocked(err["message"])
                    raise RuntimeError(err["message"])
                return msg.get("result")
            # Anything else arriving mid-call (an event, or a request from the
            # host) is dispatched now so we stay responsive and deadlock-free.
            self._dispatch(msg)

    def _read(self):
        line = sys.stdin.readline()
        while line and not line.strip():
            line = sys.stdin.readline()
        if not line:
            return None
        return json.loads(line)

    # ---- dispatch --------------------------------------------------------- #

    def _own_capability(self):
        """The capability a Button defaults to. Set before *any* serialization —
        a method that returns a new view is as common as the `ui` handler, and
        buttons in it would otherwise carry an empty capability and do nothing."""
        _CURRENT_CAPABILITY[0] = self.capabilities[0] if self.capabilities else ""

    def _view_spec(self):
        if self._ui is None:
            raise RuntimeError("this module has no UI")
        self._own_capability()
        view = self._ui()
        return view.to_spec() if hasattr(view, "to_spec") else view

    def _handle(self, method, params):
        if method in ("initialize", "describe"):
            return {"name": self.name, "capabilities": self.capabilities}
        if method == "invoke":
            inner = params.get("method")
            inner_params = params.get("params") or {}
            if inner == "ui":
                return self._view_spec()
            fn = self._methods.get(inner)
            if fn is None:
                raise RuntimeError(f"unknown method {inner}")
            return fn(inner_params, self.host)
        if method == "shutdown":
            return None
        raise RuntimeError(f"unknown method {method}")

    def _dispatch(self, msg):
        """Handle one inbound frame. Returns True if it was a `shutdown`."""
        method = msg.get("method")
        if method is None:
            return False  # a stray response; ignore
        # Events are notifications the host pushes: {method:"event", params:{topic,payload}}
        if method == "event" and msg.get("id") is None:
            p = msg.get("params") or {}
            handler = self._events.get(p.get("topic"))
            if handler is not None:
                try:
                    handler(p.get("payload"), self.host)
                except Exception as exc:  # noqa: BLE001
                    self.host.log(f"{self.name}: event handler error: {exc}")
            return False

        rid = msg.get("id")
        try:
            result = self._handle(method, msg.get("params") or {})
            # A method may return a Window/Widget object directly (like the ui
            # handler); serialize it to its spec so it's JSON-encodable.
            if hasattr(result, "to_spec"):
                self._own_capability()
                result = result.to_spec()
            error = None
        except Exception as exc:  # noqa: BLE001
            result, error = None, {"code": -32000, "message": str(exc)}
        if rid is not None:
            resp = {"jsonrpc": "2.0", "id": rid}
            resp["error" if error else "result"] = error or result
            self._send(resp)
        return method == "shutdown"

    # ---- main loop -------------------------------------------------------- #

    def run(self):
        # Subscribe to every registered event topic.
        for topic in self._events:
            try:
                self.host.subscribe(topic)
            except Exception as exc:  # noqa: BLE001
                self.host.log(f"{self.name}: subscribe {topic} failed: {exc}")

        while True:
            msg = self._read()
            if msg is None:
                break
            if self._dispatch(msg):
                break

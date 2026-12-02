# SPDX-License-Identifier: Apache-2.0
"""Client for the Decuma API, standard library only.

Every change of state is a Command (`POST /v1/commands/<name>`), every read a query
(`POST /v1/queries/<name>`). The typed methods and types in `decuma.types` are generated from the
OpenAPI document (`sdk/generate.py`); this file is the hand-written core.

    from decuma import Decuma
    d = Decuma("http://127.0.0.1:8080")                  # a person: sign in, then pick the Mandant
    d.sign_in("erika.muster@example.com", "...")
    d.mandant = d.mandant_list()["rows"][0]["mandant_id"]
    d = Decuma.from_env()                                # a harness: DECUMA_URL and DECUMA_API_KEY

Amounts arrive as decimal strings; send them as strings or `Decimal`, never as float. The result of
a Command or query carries `warnings` (code, text and `next_command` when the text names one) when
there are any.
"""

from __future__ import annotations

import hashlib
import hmac
import json
import os
import time
import urllib.error
import urllib.request
from collections.abc import Iterator
from decimal import Decimal
from pathlib import Path
from typing import Any

from decuma.types import VERSION, Methods

__all__ = ["Decuma", "Problem", "verify_webhook", "VERSION"]

#: The media types the Belegablage takes, by file extension (`upload_path`).
MEDIENTYPEN = {
    ".pdf": "application/pdf",
    ".jpg": "image/jpeg",
    ".jpeg": "image/jpeg",
    ".png": "image/png",
    ".webp": "image/webp",
    ".heic": "image/heic",
    ".xml": "application/xml",
}


class Problem(Exception):
    """A refusal of the instance (RFC 9457 problem details) with its stable code; nothing was executed."""

    def __init__(self, status: int, body: dict[str, Any]):
        self.status = status
        self.code: str = body.get("code", "internal")
        self.detail: str | None = body.get("detail")
        self.next_step: str | None = body.get("next_step")
        self.body = body
        #: A human must give or confirm this (code `needs_human`): stop and hand over, do not retry.
        self.needs_human = self.code == "needs_human"
        nxt = f" Next: {self.next_step}" if self.next_step else ""
        super().__init__(f"{self.code}: {self.detail or body.get('title', '')}{nxt}")


def _json(value: Any) -> str:
    if isinstance(value, Decimal):
        return str(value)
    raise TypeError(f"not JSON: {type(value).__name__}")


class Decuma(Methods):
    def __init__(
        self,
        url: str,
        *,
        token: str | None = None,
        mandant: str | None = None,
        language: str | None = None,
        timeout: float = 30,
    ):
        self.url = url.rstrip("/")
        #: A session token or an API-Schlüssel, sent as `Authorization: Bearer`.
        self.token = token
        #: The Mandant a session acts on (`Decuma-Mandant`); an API-Schlüssel is bound to its own.
        self.mandant = mandant
        #: `de` or `en`: the language of `detail`, `next_step` and warnings.
        self.language = language
        self.timeout = timeout

    @classmethod
    def from_env(cls, **kwargs: Any) -> Decuma:
        """`DECUMA_URL` (default http://127.0.0.1:8080) and `DECUMA_API_KEY`, as the CLI reads them."""
        return cls(os.environ.get("DECUMA_URL", "http://127.0.0.1:8080"), token=os.environ.get("DECUMA_API_KEY"), **kwargs)

    def sign_in(self, email: str, password: str, code: str | None = None) -> Decuma:
        """Signs a person in (`session.sign_in`) and keeps the session token; `code` is the second factor."""
        payload = {"email": email, "password": password, **({"code": code} if code else {})}
        self.token = self.session_sign_in(payload)["token"]
        return self

    def _send(
        self,
        method: str,
        path: str,
        body: dict[str, Any] | None = None,
        headers: dict[str, str] | None = None,
        data: bytes | None = None,
    ) -> bytes:
        h = dict(headers or {})
        if self.token:
            h["Authorization"] = f"Bearer {self.token}"
        if self.mandant:
            h["Decuma-Mandant"] = str(self.mandant)
        if self.language:
            h["Accept-Language"] = self.language
        if body is not None:
            h["Content-Type"] = "application/json"
            data = json.dumps(body, default=_json, ensure_ascii=False).encode()
        req = urllib.request.Request(self.url + path, data=data, headers=h, method=method)
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as res:
                return res.read()
        except urllib.error.HTTPError as e:
            text = e.read()
            try:
                problem = json.loads(text)
            except ValueError:
                problem = {"code": "internal", "title": text.decode(errors="replace")}
            raise Problem(e.code, problem) from None

    def _call(
        self,
        kind: str,
        name: str,
        payload: Any,
        headers: dict[str, str],
        rationale: str | None = None,
        origin: Any = None,
        dry_run: bool = False,
    ) -> Any:
        body: dict[str, Any] = {"payload": payload if payload is not None else {}}
        if rationale:
            body["rationale"] = rationale
        if origin:
            body["origin"] = origin
        if dry_run:
            body["dry_run"] = True
        text = self._send("POST", f"/v1/{kind}/{name}", body, headers)
        return json.loads(text, parse_float=Decimal) if text else None

    def command(
        self,
        name: str,
        payload: Any = None,
        *,
        idempotency_key: str | None = None,
        rationale: str | None = None,
        origin: Any = None,
    ) -> Any:
        """Any Command by name; the generated methods call this. `origin` is `{kind, id, display_name}`."""
        headers = {"Idempotency-Key": idempotency_key} if idempotency_key else {}
        return self._call("commands", name, payload, headers, rationale, origin)

    def dry_run(
        self,
        name: str,
        payload: Any = None,
        *,
        idempotency_key: str | None = None,
        rationale: str | None = None,
        origin: Any = None,
    ) -> Any:
        """The dry run of a Command (https://decuma.de/en/docs/developers/sdks): its checks and its handler, rolled back. Returns a
        `BefehlPruefung`: `result`, the refusal's `code`, `detail` and `next_step`, and `output`, what
        executing would return."""
        headers = {"Idempotency-Key": idempotency_key} if idempotency_key else {}
        return self._call("commands", name, payload, headers, rationale, origin, dry_run=True)

    def query(self, name: str, payload: Any = None) -> Any:
        """Any query by name; the generated methods call this."""
        return self._call("queries", name, payload, {})

    def rows(self, name: str, params: Any = None) -> Iterator[Any]:
        """Every row of a list query, page after page (`params` is the `Listenabfrage`; its `page` is ignored)."""
        params = {"per_page": 500, **(params or {})}
        seite, gelesen = 1, 0
        while True:
            antwort = self.query(name, {**params, "page": seite})
            yield from antwort["rows"]
            gelesen += len(antwort["rows"])
            if not antwort["rows"] or gelesen >= antwort["total"]:
                return
            seite += 1

    def upload(self, content: bytes, media_type: str) -> dict[str, Any]:
        """Stores one file unchanged in the Belegablage; returns `hash` (SHA-256) for beleg.deliver."""
        return json.loads(self._send("POST", "/v1/files", headers={"Content-Type": media_type}, data=content))

    def upload_path(self, path: str | os.PathLike[str], media_type: str | None = None) -> dict[str, Any]:
        """`upload` for a file on disk; the media type follows the extension unless given."""
        p = Path(path)
        typ = media_type or MEDIENTYPEN.get(p.suffix.lower())
        if not typ:
            raise ValueError(f"{p.suffix or p.name}: no media type known; pass media_type")
        return self.upload(p.read_bytes(), typ)

    def file(self, ref: str) -> bytes:
        """A file of the instance (an export) by the reference a Command returned."""
        return self._send("GET", f"/v1/files/{ref}")


def verify_webhook(secret: str, signature: str, body: bytes, *, now: float | None = None, tolerance: int = 300) -> dict[str, Any]:
    """Checks one webhook delivery and returns the Event `{id, type, at, data}`.

    `signature` is the header `Decuma-Signature` (`t=<unix seconds>,v1=<hex HMAC-SHA256>`), `body` the raw
    bytes as received. A wrong signature or a delivery older than `tolerance` seconds (replay) raises
    `ValueError`; an Event type this SDK has never seen is returned as it is."""
    try:
        teile = dict(p.split("=", 1) for p in signature.split(","))
        t = int(teile["t"])
    except (KeyError, ValueError):
        raise ValueError("signature header unreadable") from None
    erwartet = hmac.new(secret.encode(), f"{t}.".encode() + body, hashlib.sha256).hexdigest()
    if not hmac.compare_digest(erwartet, teile.get("v1", "")):
        raise ValueError("signature mismatch")
    if abs((time.time() if now is None else now) - t) > tolerance:
        raise ValueError("delivery outside the time tolerance")
    return json.loads(body)

# SPDX-License-Identifier: Apache-2.0
"""Client for the Decuma API, standard library only.

Every change of state is a Command (`POST /v1/commands/<name>`), every read a query
(`POST /v1/queries/<name>`). The typed methods and types in `decuma.types` are generated from the
OpenAPI document (`sdk/generate.py`); this file is the hand-written core.

    from decuma import Decuma
    d = Decuma("http://127.0.0.1:8080")
    d.token = d.sitzung_anmelden({"email": "erika.muster@example.com", "passwort": "..."})["token"]
    d.mandant = d.mandant_liste()["zeilen"][0]["mandant_id"]

Amounts arrive as decimal strings; send them as strings or `Decimal`, never as float. A Command's
result carries `warnungen` (code and text) when there are any.
"""

from __future__ import annotations

import json
import urllib.error
import urllib.request
from decimal import Decimal
from typing import Any

from decuma.types import VERSION, Methods

__all__ = ["Decuma", "Problem", "VERSION"]


class Problem(Exception):
    """A refusal of the instance (RFC 9457 problem details) with its stable code; nothing was executed."""

    def __init__(self, status: int, body: dict[str, Any]):
        self.status = status
        self.code: str = body.get("code", "internal")
        self.detail: str | None = body.get("detail")
        self.next_step: str | None = body.get("next_step")
        self.body = body
        super().__init__(f"{self.code}: {self.detail or body.get('title', '')}")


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
        sprache: str | None = None,
        timeout: float = 30,
    ):
        self.url = url.rstrip("/")
        #: A session token or an API-Schlüssel, sent as `Authorization: Bearer`.
        self.token = token
        #: The Mandant a session acts on (`Decuma-Mandant`); an API-Schlüssel is bound to its own.
        self.mandant = mandant
        #: `de` or `en`: the language of `detail`, `next_step` and warnings.
        self.sprache = sprache
        self.timeout = timeout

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
        if self.sprache:
            h["Accept-Language"] = self.sprache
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

    def _call(self, kind: str, name: str, payload: Any, headers: dict[str, str], begruendung: str | None = None) -> Any:
        body: dict[str, Any] = {"payload": payload if payload is not None else {}}
        if begruendung:
            body["begruendung"] = begruendung
        text = self._send("POST", f"/v1/{kind}/{name}", body, headers)
        return json.loads(text, parse_float=Decimal) if text else None

    def command(
        self, name: str, payload: Any = None, *, idempotency_key: str | None = None, begruendung: str | None = None
    ) -> Any:
        """Any Command by name; the generated methods call this."""
        headers = {"Idempotency-Key": idempotency_key} if idempotency_key else {}
        return self._call("commands", name, payload, headers, begruendung)

    def query(self, name: str, payload: Any = None) -> Any:
        """Any query by name; the generated methods call this."""
        return self._call("queries", name, payload, {})

    def hochladen(self, inhalt: bytes, medientyp: str) -> dict[str, Any]:
        """Stores one file unchanged in the Belegablage; returns `hash` (SHA-256) for beleg.einliefern."""
        return json.loads(self._send("POST", "/v1/dateien", headers={"Content-Type": medientyp}, data=inhalt))

    def datei(self, ref: str) -> bytes:
        """A file of the instance (an export) by the reference a Command returned."""
        return self._send("GET", f"/v1/dateien/{ref}")

# ADR 0012: Svelte single-page app served from the binary

Status: accepted (2026-11-22).

The web app is a Svelte and TypeScript single-page app, built to static files and embedded in the server binary, installable as a PWA with camera capture; native apps later wrap the same app. It contains no business rules and talks only to the REST API through a client generated from the command registry.

Considered: server-rendered pages (less JavaScript, but a second surface next to the API) and a larger framework. One binary that serves everything keeps self-hosting to a single download. Every screen is prototyped before it is built.

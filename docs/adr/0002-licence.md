# ADR 0002: Licences: AGPL-3.0 with CLA, Apache-2.0 for SDKs, kb unpublished

Status: accepted (2026-11-22).

The application layer is free and self-hostable while a hosted product is sold on top of it. The code is licensed AGPL-3.0 and contributions need a CLA, so that a third party running a modified copy as a service must publish its changes while the maintainer keeps the right to combine the open code with closed crates. SDKs and the OpenAPI document are Apache-2.0, because code that only calls the API must not inherit copyleft. The knowledge base is not part of this repository for now; if it is published it will be CC BY-SA 4.0.

Considered: permissive licences (maximum adoption, no protection against hosted clones) and source-available licences (protection, but not open source).

Consequence: the official ELSTER library ERiC has its own licence and is never distributed with this code (ADR 0009). Whether AGPL code next to ERiC raises a licence question is listed in ADR 0001.

# decuma-sdk

Client for the [OpenDecuma](https://github.com/rapha-red/open-decuma) API (German bookkeeping and tax: Journal, Belege, Umsatzsteuer-Voranmeldung and more), generated from its OpenAPI document. Apache-2.0.

```sh
# from a checkout of the repository (not published to npm)
(cd sdk/typescript && npm ci)
npm install <checkout>/sdk/typescript
```

```ts
import { Decuma } from 'decuma-sdk'

const d = Decuma.fromEnv()
console.log(await d.query('journal.list', { pro_seite: 5 }))
```

`DECUMA_URL` is the address of your instance, `DECUMA_API_KEY` an API key created there. Every Command and query of the API is a method; refusals arrive as a `Problem` with a stable `code` and a `next_step`. Guide (credentials, dry run, errors, idempotency, webhooks, the agent loop): [Developer docs](https://decuma.de/en/docs/developers).

The SDK follows Semantic Versioning together with the REST API `/v1`.

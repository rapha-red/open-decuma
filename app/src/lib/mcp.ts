// The MCP configuration of this installation, ready to paste into an agent. It names a placeholder
// until a key is given: the remote endpoint where the installation offers it (DECUMA_MCP), else `decuma mcp`.
import { app } from './app.svelte'

export const PLATZHALTER = '<API-Schlüssel>'
export const mcpConfig = (key = PLATZHALTER) =>
  JSON.stringify(
    {
      mcpServers: {
        decuma:
          app.links.mcp && app.links.mcp !== 'aus'
            ? { type: 'http', url: `${location.origin}/mcp`, headers: { Authorization: `Bearer ${key}` } }
            : { command: 'decuma', args: ['mcp'], env: { DECUMA_URL: location.origin, DECUMA_API_KEY: key } },
      },
    },
    null,
    2,
  )

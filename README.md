# disease-mcp

**TL;DR for humans:** an [MCP](https://modelcontextprotocol.io) server that lets an AI
assistant look up disease case and death data (from OWID, WHO, WHO GHO, FluNet,
OpenDengue, NCDC and INSP) through the [Disease API](https://disease.blackcatzlab.tech).
Every figure comes with its source, source URL and licence. All you need is the API's URL: no registration, no
token. Install with
`cargo install --locked --git https://github.com/jonperron/disease-mcp`, then add it
to your client (below).

## Tools

All tools are read-only and return the API's JSON as text. Errors (bad dates, API
4xx/5xx, missing configuration) come back as tool errors that say how to fix the call.

| Tool | Summary | Parameters |
|------|---------|------------|
| `disease_list_diseases` | List the diseases that have case and death data. Start here. | none |
| `disease_list_countries` | List the countries one source covers for one disease. | `disease` (full name from `disease_list_diseases`, e.g. `Mpox`); `source` (one of the disease's `sources`, e.g. `WHO`) |
| `disease_get_measures` | Get case and death counts for one disease from one source over a date range, per country. Reporting frequency varies by disease and source. | `disease`; `source`; `since`, `until` (inclusive, `YYYY-MM-DD`); `country` (optional, e.g. `France`) |

`disease` is the full name, case-insensitive: partial names return nothing. `source` is
required and exact, one of the disease's `sources` from `disease_list_diseases`.

The tool descriptions tell the assistant to:

- query one source at a time and never add two sources' figures together;
- cite each figure's `source` and `url`;
- describe a figure as calculated when its `newCasesDerived` or `newDeathsDerived` flag is
  true (calculated from running totals, not published by the source);
- narrow the request when the response says `truncated` (the oldest rows were left out).

The API is rate-limited: keep date ranges narrow and filter by country.

## Configuration

The host (your MCP client, Docker or Glama) supplies the API URL as an environment
variable, never as a tool argument. The API needs no credentials.

| Variable | Required | Description |
|----------|----------|-------------|
| `DISEASE_API_URL` | yes | API base URL, e.g. `http://localhost:3001` |

The server starts and lists its tools without it (so registries can introspect it),
but tool calls fail with an error naming the missing variable.

This project was called `outbreaks-mcp` until 2.0. The old `OUTBREAKS_API_URL` is
still read when `DISEASE_API_URL` is unset, but rename it in your config. The tools
were renamed from `outbreaks_*` to `disease_*`. Earlier versions also needed
`OUTBREAKS_APP_ID` and `OUTBREAKS_TOKEN`. They are now ignored, so you can remove them.

## Client setup

The server speaks MCP over stdio, so any MCP client can launch it. The snippets use
`disease-mcp` from `cargo install` (on `PATH`); use an absolute path or the Docker
command otherwise.

### Claude Code

```bash
claude mcp add disease \
  -e DISEASE_API_URL=http://localhost:3001 \
  -- disease-mcp
```

### Claude Desktop, Cursor, Windsurf and other `mcpServers` clients

In `claude_desktop_config.json`, `~/.cursor/mcp.json`,
`~/.codeium/windsurf/mcp_config.json` or your client's equivalent:

```json
{
  "mcpServers": {
    "disease": {
      "command": "disease-mcp",
      "env": {
        "DISEASE_API_URL": "http://localhost:3001"
      }
    }
  }
}
```

### VS Code

In `.vscode/mcp.json`:

```json
{
  "servers": {
    "disease": {
      "type": "stdio",
      "command": "disease-mcp",
      "env": {
        "DISEASE_API_URL": "http://localhost:3001"
      }
    }
  }
}
```

## Docker

```bash
docker build -t disease-mcp .
docker run -i --rm \
  -e DISEASE_API_URL=... \
  disease-mcp
```

`-i` is required: the container talks MCP on stdin/stdout. In a client config, use
`"command": "docker"` with these as `args`. From a container, `localhost` is the
container itself; use a reachable host (e.g. `host.docker.internal`) for a local API.

Released images are published to `ghcr.io/jonperron/disease-mcp` (tags `X.Y.Z` and `X.Y`),
so `docker pull ghcr.io/jonperron/disease-mcp` works without building.

## Glama

The repository is set up for [Glama](https://glama.ai) (`glama.json`, `Dockerfile`).
Glama runs the stdio server and exposes it over Streamable HTTP. Set
`DISEASE_API_URL` in the Glama deployment's environment. A hosted server needs a
publicly reachable Disease API URL, not `localhost`.

## Development

```bash
cargo build --release   # binary: target/release/disease-mcp
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

## License

MIT, see [LICENSE](LICENSE).

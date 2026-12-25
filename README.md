# Photos of no-w-here

> "What we see exists only in relation to what we don't see."

A map of my photographs. Every photo from an Instagram archive gets one place on an island, next to photos with similar colours, composition and dates. You can wander around it like on a map and open any photo.

## How it works

1. The owner uploads an Instagram export (JSON, one or several ZIP files) on the `/upload` page.
2. The server re-encodes the photos without EXIF, describes how each one looks and arranges them with linear assignment sorting: blur the map, move photos to the cells that look most like them, repeat with a smaller blur.
3. This is done for five balances of colour and time, and visitors switch between them with a slider.
4. Every map is cut into tiles on three zoom levels, and the browser draws only the visible ones with WebGL2.

New photos extend the coast of the island. The old ones stay close to where they were.

| Crate | What it does |
|---|---|
| `layout` | the shape of the island and the arrangement of photos |
| `server` | Axum API, archive import, tiles, SQLite |
| `map` | the map itself: WebGL2, panning, zooming |
| `web` | the interface around the map, Yew |

## Development

Needs Rust 1.97, the `wasm32-unknown-unknown` target and [Trunk](https://trunkrs.dev) 0.21.

```bash
ADMIN_PASSWORD=local-test-password cargo run --release -p server   # http://127.0.0.1:8080
cd crates/web && trunk serve --port 8000                           # http://127.0.0.1:8000, proxies the API
cargo test -p layout -p server -p map
```

| Variable | Default | |
|---|---|---|
| `ADMIN_PASSWORD` | required | password for uploads, at least 16 ASCII characters without spaces |
| `DATA_DIR` | `data` | photos, tiles and the database |
| `WEB_DIR` | `crates/web/dist` | built interface |
| `BIND` | `127.0.0.1:8080` | |

A push to `master` builds the image and deploys it to photos-of-no-w-here.lurking-exorcist.dev.

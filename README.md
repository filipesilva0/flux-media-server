<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="branding/flux-horizontal.svg">
    <img src="branding/flux-horizontal-light.svg" alt="Flux" height="96">
  </picture>
</p>

<h1 align="center">Flux Media Server</h1>

<p align="center">Films and TV, your whole home media stack in one self-hosted app.</p>

> [!WARNING]
> **Pre-alpha preview.** Flux scans your film and TV folders and fills the Library with them, with posters and details from free sources (TVmaze, Wikidata and Wikipedia, plus TMDB if you add your own free key). Films and episodes play in the browser: directly when the browser can open the file, otherwise converted on the fly with ffmpeg. Flux searches the indexers you turn on and downloads releases with its own torrent engine, then renames them and files them into your library. Star or watch the repo to follow along.

## What Flux is

Flux replaces the pile of apps a home media server usually needs with one Docker app and one cinematic web UI:

| Instead of | Flux does it built in |
|---|---|
| Jellyfin / Plex | Libraries, streaming, transcoding, a proper player |
| Radarr / Sonarr | Wishlist, upgrades, auto-organize and renaming |
| Prowlarr | Torznab and Newznab indexers |
| Bazarr | Subtitles |
| qBittorrent | A built-in download engine (an external client stays optional) |

Highlights planned for v1:

- **Web UI** with a cinematic Home, Library, Explore, Wishlist and a dedicated Server page.
- **Player** with chapters, a queue, bookmarks, track and subtitle controls, intro skip and a rating card at the end of every film or episode.
- **Choose-a-folder libraries.** Point Flux at the folders Jellyfin or Plex already use. Nothing is copied, and folders other apps still use stay read-only until you let Flux take over.
- **Migration** of history, ratings and wanted lists from Jellyfin, Plex, Radarr, Sonarr and qBittorrent.
- **Safe updates**: nightly backups, a backup before every update, automatic rollback if the health check fails.
- **Secure by default**: the first account is the admin, and only the admin can change files, settings or services.
- **Private remote access** through your own Tailscale. No open ports, no Flux relay.

Flux ships with **no content sources**. Like Stremio, you add your own.

## Install (Docker)

```bash
git clone https://github.com/filipesilva0/flux-media-server.git
cd flux-media-server
docker compose up -d
```

Then open `http://<your-server>:8484` and follow the setup wizard.

See [`docker-compose.yml`](docker-compose.yml) for the ports and volumes. The image is `ghcr.io/filipesilva0/flux-media-server:latest` (x86-64).

## Install on ZimaOS

1. Open the ZimaOS dashboard and go to **App Store**.
2. Click **+** in the top right, then **Install a customized app**.
3. Click **Import**, paste the contents of [`zimaos/docker-compose.yml`](zimaos/docker-compose.yml) and press **Submit**.
4. Open Flux from the dashboard and follow the setup wizard.

Flux mounts `/DATA`, so its folder picker shows the same folders as ZimaOS Files.

## Downloads

Press **Download** on any release in a search (Settings › Downloads, or Find releases on the Wishlist). Flux downloads it with its built-in torrent engine into `/DATA/Downloads/Flux` (change it in Settings › Downloads), shows the progress under Wishlist › On its way, and when it's done renames it and moves it into your library:

```
Movies/Heat (1995)/Heat (1995).mkv
TV Shows/Severance/Season 01/Severance - S01E01 - Good News About Hell.mkv
```

Only video and subtitle files are downloaded; samples, `.nfo`, `.exe` and the like are skipped. Downloads work without opening anything on your router. Forwarding port 6881 (TCP and UDP) to the server lets more people connect, which makes downloads faster. Set `FLUX_TORRENT_PORT` to use another port.

## Development

| Folder | What's in it |
|---|---|
| `server/` | The Flux server (Rust, axum). Serves the web UI and the API on port 8484. |
| `web/` | The web UI. For now these are the design prototype's pages, run by a tiny runtime in `flux-ui.js`. |
| `zimaos/` | The compose file for installing on ZimaOS. |

Run it locally:

```bash
cd server
FLUX_WEB_DIR=../web cargo run
# open http://localhost:8484
```

Every push to `main` builds the Docker image and publishes it to `ghcr.io/filipesilva0/flux-media-server:latest`. A tag like `v0.1.0` also publishes `0.1.0` and `0.1`.

## Roadmap

| Version | What's in it |
|---|---|
| **v1** | Films and TV: server, libraries, player, ratings, wishlist, indexers, downloads, auto-organize, subtitles, migration, Server page, backups and updates |
| v1.1 | Big-screen (10-foot) UI, profiles, built-in Tailscale |
| v2 | Optional local AI (vibe search, recommendations), like Immich |
| v3 | Phone and TV apps |

## Licence

Flux is **open core**. Everything in this repository is free and open source under the [GNU AGPL-3.0](LICENSE). Optional paid **Flux Plus** modules (for example phone and TV apps and Watch Party) will be separate and are not part of this repository.

The Flux name and logo are not covered by the AGPL. Please don't use them for forks.

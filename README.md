# 360arr

The fleet's *arr remote for the Violet phone — an NZB360-class remote built for Andrew's stack, talking to each service's own API directly on the home LAN.

**v1.0.0 (Parity Core)**

- **Downloads, both clients, one view** — SABnzbd + NZBGet combined queue with the owning client named on every job; per-job pause/resume/priority/category/delete; per-client pause-all, history, speed limits in each client's own units; add NZB by URL.
- **Sonarr + Radarr** — library + detail, Wanted/Missing, queue, calendar, automatic and interactive search + grab, add with root folder + quality profile, monitored toggles, season/episode drill-down (Sonarr), custom-format score + file quality (Radarr).
- **Lidarr** — artist + album catalogue, Wanted/Missing albums, queue, calendar, search triggers.
- **Universal calendar**, fixed home dashboard, and a health strip — every service Up/Down in words.
- **Setup that tests itself** — NAS host pre-filled, services probed, each credential live-tested when entered; a credential that doesn't answer is refused and never saved as connected.

## Building

This tree is the app source. It builds inside a VioletOS tree at `apps/open/360arr`, against `apps/lib/violet` (base upstream commit `2c13a5b`). The release asset `360arr-aarch64.elf` is a statically linked, stripped aarch64 ELF installed on the phone through LaunchBay Violet.

## Notes

- Capabilities: `net` only (see `manifest.txt`).
- No credentials in the repo or the binary — service keys live only in the app's private storage on the phone; the only pre-filled value is the NAS host as the setup default.
- Home-Wi-Fi only by design; foreground polling only (VioletOS has no push).
- `CLIENT-API.md` documents the service API contracts the app is built against.

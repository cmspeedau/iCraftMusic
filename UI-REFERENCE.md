# UI Reference: Desktop Music Players

Status: reference notes and a proposed direction. Nothing here is implemented.
Captured: 2026-11-14, from public product pages. Images were viewed locally and are not committed, to keep third-party screenshots out of the repository.

## Sources

| Player | What was captured | Where |
|---|---|---|
| Feishin | Album detail with sidebar, track table, player bar | `raw.githubusercontent.com/jeffvli/feishin/development/media/preview_album_detail.png` |
| Feishin | Full-screen player with lyrics panel | `raw.githubusercontent.com/jeffvli/feishin/development/media/preview_full_screen_player.png` |
| Tauon | Album gallery next to the playlist | `tauonmusicbox.rocks/_astro/cgal.Ghj_oXwz_IqToe.webp` |
| Elisa (KDE) | Main window with library sidebar, album grid, playlist panel | `cdn.kde.org/screenshots/elisa/elisa.png` |
| Cover Flow | Geometry: covers on a curve, reflections, captions | `upload.wikimedia.org/wikipedia/commons/5/5d/Coverflow.svg` (CC BY-SA 4.0, Wikimedia Commons) |

Apple Music is the model named in `README.md`, but no freely licensed screenshot was available, so it is not described here as an observed reference. Except in the Cover Flow section, which is built from the geometry diagram, everything below was read off the captured screens.

## What repeats across the four

1. A neutral shell carries the whole app, and one accent marks the item that is playing. Feishin titles the playing row in its accent; Tauon outlines the playing album in orange; Elisa marks the current track with a play glyph and bold weight.
2. The transport is always visible at the bottom, never behind a menu. All four keep it 56 to 72 px tall with artwork, title, artist, transport, seek, and elapsed/total time.
3. The library is a sidebar hierarchy, not a top nav. Icon plus label rows, grouped under library, playlists or genres, with the current destination marked by fill and weight.
4. The track list is the centre of gravity: track number, title, right-aligned duration, hairline row separators, and a hover background that reveals the play affordance.
5. Color comes from the artwork, and only in the now-playing area. Elisa tints its header from the album cover; Feishin's full-screen player derives its backdrop the same way. Every other surface stays neutral.
6. Durations and counts use fixed-width figures, so the right edge of a list stays aligned while scrolling.
7. Empty and unconfigured states name the action. Feishin's first run asks for a server before showing an empty library.
8. Density is a choice, not an accident: Tauon and Elisa fit 12 to 20 rows in the visible list, Feishin fits 9 at the same window height.

## Adopt, adapt, reject

Reasons are written because every visual decision needs one (R-31).

| Pattern | Seen in | Decision | Reason | egui note |
|---|---|---|---|---|
| Accent marks the playing row | Feishin, Tauon, Elisa | Adopt | One moving target is what a player is about; the accent earns its place by marking state, not decoration | `RichText` color plus a 2 px accent rect; keep the play glyph so state is not color-only (R-39) |
| Persistent now-playing bar | all four | Adopt | It is the spine of the product; the current footer proves the shape but not the hierarchy | Bottom `Panel` with fixed 64 px content height |
| Sidebar with grouped, icon plus label rows | Feishin, Elisa | Adopt | A music library is a hierarchy, and the sidebar is where the user returns | `Panel::left`, rows as `SelectableLabel` with a leading glyph |
| Track table with tabular durations | all four | Adopt | Scanning a list is comparing durations and titles; proportional digits break the column | `egui::Grid` or a sized row layout with `TextStyle::Monospace` only for digits |
| Artwork-derived color, one region | Elisa, Feishin | Adopt, with a dose cap | The user's own covers are the only color the app should take from the user; one region at a time keeps it from becoming a page-wide glow (R-01, R-13) | Now-playing header only, after metadata exists; until then a neutral tile |
| Hover reveals play on a row or cover | Elisa, Feishin | Adopt | Reduces permanent chrome in a dense list while keeping the action discoverable | `Response::hovered` plus a button drawn on hover; must also exist on keyboard focus (R-32) |
| Queue as a panel attached to the player | Feishin, Elisa | Adopt | The queue belongs to what is playing, not to a separate window that can be lost behind the app | Right `Panel` toggled from the transport; keep Escape to close (R-32) |
| Uppercase 11 px section labels | Feishin, Elisa | Adapt | Allowed only where it names a real page type or column, never as decoration over a group (R-06) | Use sentence case for group headers; reserve caps for column headers |
| Large album header with title, meta line, actions | Feishin, Elisa | Adapt | Good once albums and metadata exist; premature now, because there is no album entity to head | Detail header in the Albums view: 120 px cover, one meta line, one Play album action |
| Star ratings, hearts, favourites | Feishin, Elisa, Tauon | Reject for now | No rating or favourite data model exists, so these would be dead controls (R-26, R-38) | Add only with persistence and a reason |
| Play count and "5077 plays" style lines | Feishin | Reject | We do not track plays; printing a number we cannot source is fabrication (R-17) | Show track count only, which is real |
| Three play entry points in one header | Feishin | Reject | Play, Next and Last in a row leave the user guessing which one starts the album | One play action per album, once albums exist |
| Duplicate now-playing header and playlist panel | Elisa | Reject | Two regions showing the same track split attention and double the maintenance | The player bar is the only always-visible now-playing surface |
| 370 px sidebar, 210 px artwork, 1900 px screens | Feishin, Elisa | Reject | The app supports 560 px as its minimum width; copying these proportions breaks it (R-03) | Sidebar 200 px, collapsing to a 56 px rail below 880 px |
| Custom layout builder, MilkDrop, visualiser | Tauon | Reject | Out of scope for the current roadmap and a large surface of its own | None |
| Save and Load playlist buttons | Elisa | Reject | Playlists are not implemented; buttons would be inert (R-26) | Ship them with playlists |

## Proposed composition

Three window states, defined by where the content stops working, not by device names:

| Width | Sidebar | Track columns | Player bar |
|---|---|---|---|
| 1000 px and above | 200 px, labels and glyphs | Number, title, album, duration | Art, title, transport, seek, time, queue, volume |
| 880 to 999 px | 200 px | Number, title, duration | Same, volume moves into the overflow |
| 560 to 879 px (the app minimum) | 56 px icon rail, tooltips carry the names | Number, title, duration | Transport, title, seek, time; queue stays; volume drops |

Layout at the default 1100 x 720:

```
+---------------------------------------------------------------+
| iCraftMusic                     [ search ]      [Refresh]     |
+----------+----------------------------------------------------+
| LIBRARY  | Music          40 files  [Add files] [Add folder]   |
| Music *  |----------------------------------------------------|
| Movies   |  #  Title                              Album    3:45 |
| TV Shows |  1  Track one                          Album A  3:45 |
| Podcasts | >2  Track two  (playing: accent bar)   Album B  4:02 |
|          |  3  Track three                        Album B  2:58 |
|          |                                                    |
+----------+----------------------------------------------------+
| [art] Title / Artist   |<  >  []  >|  ===seek===  1:02/4:02  Q |
+---------------------------------------------------------------+
```

Rules that follow from the references:

- The sidebar lists Music first. Movies, TV Shows and Podcasts follow in the same group and use the iTunes collection model below; where playback is missing, the screen says so rather than pretending.
- Music has three views: Tracks, Albums and Cover Flow. The switch sits in the content header and appears only once albums exist, because a view over an empty set is a dead control (R-26). Tracks stays the default until then.
- The player bar is one row at 64 px, with a 40 px artwork tile. Until metadata exists the tile is a neutral square with no invented cover.
- The playing row carries an accent bar, an accent title, and a play glyph, so it reads at a glance and survives color blindness.
- The queue opens as a right panel from the player bar, 280 px, and closes with Escape and its own button.
- Empty states name the cause and the action: "No tracks yet. Add a folder to scan your collection." Search with no hits says which term and offers to clear it.

## Albums view

Status: specified, not implemented. `ROADMAP.md` line 39 asks for music browsing layouts with an artwork fallback, and this view depends on the same album entity, tags and artwork as Cover Flow.

The album is the browsing unit for a music library, and the track list is its detail. Covers are fast to recognise, and a grid gives them size without the one-at-a-time cost of Cover Flow. Tracks, Albums and Cover Flow are the three views in the Music header. Tracks stays the default until albums exist, and the view choice is remembered per section.

Layout:

- Adaptive grid of square covers: minimum tile 120 px, 14 px between columns, 16 px between rows, 8 px between cover and text.
- Columns: 3 at 560 px, 4 at 880, 6 at 1100, capped at 8 so an ultrawide window does not become a wall of covers.
- Tile: cover, album title at 13 px, artist at 11.5 px, each one line with ellipsis. The year lives in the detail, not under the cover, because a third line doubles the text under every tile.
- Sort: Artist (A to Z, then year), Album (A to Z), Year (newest first), Recently added. Sorting is stable and case-insensitive, and unknown values go last.
- No reflections and no 3D in the grid. Both belong to Cover Flow; repeated forty times they are glare.

Detail:

- At 1000 px and above the album opens in a 320 px panel beside the grid, which keeps the browsing context and leaves four columns at 1100 px.
- From 560 to 999 px the album takes the content area, with a Back control that returns to the grid with its scroll position and focused tile intact. A 320 px panel at these widths leaves two columns or fewer.
- Header: 120 px cover, title at 20 px, artist at 13 px, one meta line (year and track count, plus total duration when known), and one Play album action. No rating, no play count, and no second play entry point; the earlier reject rows still apply.
- Track rows reuse the list: number, title, right-aligned tabular duration, playing row in the accent. Multi-disc albums get a disc heading before each disc, with numbers restarting.
- Escape closes the panel at wide widths. Back does the same below 1000 px.

Interaction:

- The grid is one keyboard stop. Arrows move by tile, Home and End move along the row, Enter opens the focused album, Space plays it.
- A click opens the album. Hovering a cover reveals a play badge that plays the album without opening it; the same badge appears on keyboard focus, so it is not pointer-only (R-32).
- Focused and playing stay separate. A 2 px text-color ring marks focus; an accent bar and badge mark the playing album. Both can land on the same tile.
- Back restores the grid's scroll position and focus. The playing album keeps its place in the sort order rather than being pinned to the front.

Missing and unknown data:

- An album without artwork gets a neutral tile with a glyph. Title and artist sit outside the cover, so the tile stays identifiable without art.
- Files without album tags group under "Unknown album" and "Unknown artist", sorted last and never hidden.
- Tile text never claims data the library lacks: no year separator and no track count when there is none.

Empty states:

- No albums at all: "No albums yet. Add a folder to scan your collection."
- A search with no matches names the term and offers to clear it, and the view switch stays visible so the user can return to Tracks.

Tests that come with it: column math at 560, 880 and 1100 px; stable sort with unknown values last; opening an album and returning restores focus; missing artwork; unknown album grouping; disc order.

Albums view habits not copied:

- Masonry: covers are square, and irregular heights scatter the eye for no gain.
- Hover zoom that changes layout size: the grid jumps under the pointer.
- A hero banner on the section: the large header belongs to one album, not to the library.
- Play counts, stars and hearts: no data model, and the earlier reject rows still hold.
- Reflections under every tile: reserved for Cover Flow.

## Cover Flow view

Status: specified, not implemented. Phase 2 of `ROADMAP.md` already names it, and it depends on three things the app does not have: album grouping, title and artist tags, and artwork. `src/media/metadata.rs` returns duration, sample rate, channels and codec only. The source for this section is a geometry diagram, not a product screen; the pattern comes from iTunes 7 to 10, and no freely licensed capture of that player was found, so this specifies the arrangement and what egui can draw, not a pixel copy.

Cover Flow is for recognising an album by its cover, not for finding a track by name. Five covers fit where the list shows twenty rows, so it is an optional view switched from the Music header, and the list stays the default. The switch appears only once albums exist, because a view over an empty set is a dead control (R-26).

Geometry, by window width:

| Window width | Center cover | Side covers | Visible | Caption |
|---|---|---|---|---|
| 1000 px and above | 180 px | 0.78 at 118 px, 0.62 at 214 px, 0.52 at 296 px; rotate 42, 50 and 56 degrees | 7 | Title, artist, year, track count |
| 560 to 999 px | 140 px | 0.78 at 92 px, 0.62 at 168 px; rotate 42 and 50 degrees | 5 | Title, artist, track count |

The caption sits under the center cover only. Seven captions at 9 px are noise and stop working at 560 px. The caption drops the track count before it truncates the artist.

Two states, kept apart:

- **Focused** is the album the arrows and Enter act on. It carries a 2 px inset ring in the text color, drawn only for keyboard focus.
- **Playing** is the album that produced the current track. It carries an accent bar on the cover's bottom edge and a small play badge, and the player bar repeats the same fact.
- The two can be the same album. Opening the view focuses the playing album when there is one.

Interaction:

- Left and Right move one album and clamp at the ends. Wrapping loses the user's place in a long library.
- Home and End jump to the first and last album.
- Enter opens the focused album; Space plays it from the start.
- A click on a side cover brings it forward; a click on the center cover opens it; a double click plays. Single click is not play, because inspecting an album should not start audio.
- Horizontal wheel and drag snap one album at a time. There is no free spin and no idle drift.
- The carousel is one keyboard stop. Once focused the arrows belong to it; Tab leaves it.

Motion: 180 ms ease-out for the snap, covers only. No idle rotation, hover lift or parallax. The app carries a Reduce motion preference and snaps instantly when it is on. egui 0.37 does not read the operating system setting, so the app must not claim that it does.

Rendering in egui:

- One `epaint::Mesh` per visible cover with textured vertices (`Vertex { pos, uv, color }`), with the four corners placed from the projected quad.
- Subdivide each cover into a 6 by 6 grid. Texture interpolation is affine inside a triangle, so one quad shows a diagonal seam on a rotated cover; the grid hides it.
- The reflection is the same texture with a flipped v coordinate, 45 percent of the cover height, alpha falling to zero. egui has no cheap blur, so the falloff is a gradient, not a blur.
- At most seven texture handles stay live, sized to the largest drawn size at the current pixels per point, with offscreen albums evicted. Decode and downscale off the UI thread, show the neutral tile until the texture arrives, and never decode inside `update`.
- No shadow blur. A low-alpha edge behind the center cover only, or no shadow at all.

Missing artwork:

- A neutral tile with a small music glyph, never a generated letter or a stock image. Title and artist still appear in the caption.
- If more than half of the albums lack artwork, one line above the carousel says so: "12 of 30 albums have no artwork. Add covers or switch to List." Albums are never hidden.
- Artwork comes from embedded pictures and a sidecar file in the album folder, cached under the application data directory as `ROADMAP.md` line 30 requires. Nothing is fetched remotely and nothing is written into the media file.

Accessibility:

- Focused and playing are not color-only: the ring, the badge, the caption and the player bar each carry the state (R-39).
- Each cover has an accessible name of title and artist, and the caption is text.
- The list stays one click away and remains the default, so Cover Flow is never the only route to an album (R-32).
- At 560 px the center cover is 140 px, above the 44 px target, and side covers stay clickable after scaling.

Dependencies, in order:

1. Tags for title, artist, album, year and track number, then album grouping with disc order.
2. Artwork extraction and a cache.
3. A persisted view choice per section.
4. The carousel itself.

Tests that come with it: album grouping and ordering; focus clamping, Home and End; Enter on the focused album; a 560 px layout test that keeps the widest drawn cover inside the content rect; texture cache eviction; and the no-artwork notice threshold.

Cover Flow habits not copied:

- Auto-rotate or idle drift: decoration in a library tool.
- Free spin with momentum: it never settles and fights the keyboard.
- Hover tilt: motion without information.
- Dock magnification: it moves targets under the pointer.
- Seven captions under seven covers: unreadable at this density.
- Reflections under every cover at full alpha: glare; one reflection per cover, capped.
- Cover Flow as the only view: it hides most of the library and is slow for track lookup.

## Movies, TV Shows and Podcasts

Status: video playback is now implemented for Linux via an embedded GStreamer surface (GPU/iGPU decode preferred, CPU fallback). Grouping, tags and artwork are still missing, so each section still shows a flat file list until those arrive. This section specifies the collection model borrowed from iTunes for the three non-music kinds.

The model, borrowed:

- One kind, one browsing unit. Movies: the film. TV Shows: the show, then the season, then the episode. Podcasts: the show, then the episode.
- A grid of art, then a detail with a header and a list. iTunes used the same three pieces for all of them, and the consistency is the point: once the user has learned one kind, the others cost nothing.
- The kind switch stays in the sidebar. iTunes put it in a top-left popup because the same window also held Audiobooks, Apps, Tones and more; here the sidebar already does that job, and a second switch would only contradict it.

Shared shell:

- The content header and sort control follow Music, at the same positions and sizes. These kinds have one view each, so no view switch appears.
- Movies and TV Shows use 2:3 posters, 120 px wide at minimum, 14 px between columns and 16 px between rows. Column count depends only on width, so posters land in the same 3, 4 and 6 columns as album covers; the taller rows are the only difference.
- Podcasts use 1:1 art and inherit the album grid exactly, including its column counts and its 8 column cap.
- Under a tile, one line is mandatory and two are the maximum. Movie: title, then year and runtime when known. Show: title, then season count when known. Podcast: title, then episode count when known. A missing second line is a shorter tile, not a guessed value.
- Detail replaces the grid below 1000 px and opens in a 320 px panel beside it at 1000 px and above, the same rule as albums, so the three kinds do not each invent a different split.

### Movies

- Sort: Title (A to Z), Year (newest first), Recently added. No director or genre sort, because neither is read.
- Detail header: 120 px wide poster, title at 20 px, one meta line (year, runtime) built only from values present.
- One action, and it is honest. Video playback now works through an embedded GStreamer surface (GPU/iGPU first, CPU fallback), so the primary action is Play; "Show in folder" remains as a secondary action. A disabled Play button is no longer needed.
- No watch progress bar, no Continue watching row, no star rating, no poster badge, no watched checkmark. None of that data exists, and an invented progress bar is a lie the first time someone resumes a film.

### TV Shows

- Show tile: poster, show title, "N seasons" only when seasons are known.
- Detail: show header, then a season selector as a row of small buttons ("Season 1", "Season 2"), then the episode list. The list columns are number, title and duration.
- A show with a single season skips the selector; one button that does nothing is not a control.
- Loose video files with no show identity collect under "Loose episodes", sorted last and named by their file names. The app never guesses a show from a file name. Parsing `S01E02` is a plan, and `ROADMAP.md` does not yet contain it, so it is not behavior.

### Podcasts

- Square art grid, show title, and episode count when known.
- Detail: show header, then episodes newest first. An episode row carries the date, the title and the duration.
- No unplayed badge, no progress, no download state: none of it is stored.
- A folder of audio files with no podcast tags groups under "Unfiled episodes", sorted last. The files are still playable through the existing audio path, so this section does not block playback the way the two video sections do.

### What the flat lists do today

- Until tags and grouping exist, each kind shows the list it shows now, headed by the section name and the file count. The proposed grid is the target, not the current behavior.
- MP4 is in both the audio and the video extension list (`src/app.rs` lines 124 to 127), so one file can land in Music and in Movies. The duplicate is a known defect. Fixing it needs one classification rule, by container or by stream content, decided before the grid is built. It is not a reason to build the grid first.
- The empty states already exist per section and stay as they are; the grid adds no new empty case.
- The player bar is unchanged. Music and Podcasts can fill it; Movies and TV Shows do not, and a video section must not show a transport that cannot act on anything. Video now plays in an embedded surface inside the content area instead.

What the mockup shows, and what it does not: the grid, the detail, the season selector and the episode order. It does not show playback, real artwork, or grouping that the app cannot yet perform.

Movies and TV Shows habits not copied from iTunes:

- The top-left kind popup: the sidebar owns the switch.
- Faux-leather chrome, glossy reflections and a dark shell that had no light counterpart.
- Ratings, play counts and watched checkmarks: no data model.
- Cover Flow over posters by default: it is an opt-in music view, and 2:3 art changes the geometry anyway.
- Guessing a show from a file name and filing the file under it silently.

Tests that come with it: 2:3 column math at 560, 880 and 1100 px; square grid columns unchanged from albums; season selector hidden for a single season; episodes newest first; loose files sorted last under their own group; one MP4 classified into exactly one section.

## Color and type

The idea taken from Elisa and Feishin: the shell is neutral, one accent marks the playing item, and the user's artwork supplies color later. The palette below is a proposal for `DESIGN.md`, measured with the antislop contrast script.

| Token | Dark | Light | Contrast | Use |
|---|---|---|---|---|
| background | `#1A1917` | `#F7F4EE` | | window and panel fill |
| surface | `#232220` | `#FFFFFF` | | player bar, hovered row |
| line | `#35322D` | `#DDD6C8` | 1.38:1 / 1.32:1 | hairline separators only, never a control boundary |
| text | `#EDEAE4` | `#1C1B18` | 14.63:1 / 15.69:1 | titles, table text |
| muted text | `#A8A29A` | `#6E6A63` | 6.94:1 / 4.90:1 | secondary lines, never below 12 px |
| accent | `#C9A227` | `#8A6A12` | 7.26:1 / 4.61:1 | playing row, focus ring, one primary action |

Why brass on warm charcoal rather than a brand color: it reads as hi-fi equipment, not as a streaming service, and it leaves the whole hue wheel free for album art. The accent is used in three places at most, and never on body text.

Typography: keep the bundled family for now, because bundling a face is a licence and asset decision that has not been made (R-23). Durations and counts use tabular figures. Three sizes carry the app: 20 px screen title, 14 px body and row text, 12 px meta. Meta text uses the full text color, never `weak()`.

Artwork color, when it arrives: a single now-playing region may tint itself from the cover, using the cover's dominant color at low saturation behind the player bar or the full-screen view. One region per screen, never behind the library list, and the tint never carries text contrast on its own (R-01, R-25).

## What this settles from the audit

- Finding 2 and 3: the three width states above replace the single fixed row, so the top bar and player bar fit at 560 px.
- Finding 10: Music is primary; the other sections stop reading as peers and carry an honest status.
- Finding 17: empty states name cause and action.
- Findings 18, 19, 20, 21: the palette, the accent rule, and the written reasons above become the tokens `DESIGN.md` records.
- R-32: the carousel is one focus stop with arrows, Home and End, Enter and Space, and the list remains one click away.
- R-26: the Cover Flow switch appears only when albums exist.
- R-39: focused and playing are separate states, each with a shape cue as well as the accent.
- R-13: the accent stays on playing and focus; the covers carry the color.
- R-03: the album grid reflows to 3 columns at 560 px and 6 at 1100, instead of assuming a desktop window.
- Finding 17: the album grid and the panel each have a named empty state.
- Finding 3 stays a visual defect until the player bar is rebuilt, and findings 5, 6, 7, 8, 9 are interaction fixes that this layout does not solve on its own.

## Open decisions

- Typeface, if the bundled family is not enough.
- Artwork pipeline and the empty artwork tile.
- Albums and artists as entities, which unlock the large header and the Cover Flow view.
- Default view once albums exist: Tracks (proposed) or Albums, with Cover Flow staying opt-in, and whether the choice is global or per section.
- Album detail: split panel at 1000 px and above (proposed) or a full screen at every width.
- Reflections: ship them at all, and whether they stay on the light theme.
- Artwork cache: size cap and format, and whether sidecar files are read by default.
- Posters: reuse the Cover Flow carousel for movies and shows once posters exist, or keep it music-only and give video only the grid.
- Kind switch: the sidebar (proposed) or an iTunes-style control in the header.
- Whether playlists arrive before or after device sync.

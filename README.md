# Plinth

From an idea to a finished 3D print, for Snapmaker printers.

Describe something, paste a link or drop a file. Plinth builds the model, checks it three times
(solid, printable, seen from 18 sides), slices it and then asks you. Nothing prints until you
approve it and confirm that the plate is empty.

## Use it

- **Windows:** run the installer in `target/release/bundle/nsis`.
- **Mac and Linux:** `npm ci` in `web`, then `web/node_modules/.bin/tauri build` in this folder.
- **iPhone and iPad:** open `ios/Plinth.xcodeproj` in Xcode 16 or newer, choose your team under
  Signing, and press Run. On the computer: Settings, "Let other devices connect", scan the code.
- **Without a window:** `cargo run --release -p plinthd`

On first start, press Install to fetch Snapmaker Orca and the CAD kernel. Blender comes from blender.org.
Plinth uses the AI subscriptions you are already signed in to (Claude Code, Codex, Antigravity).

## MakerWorld and other sites

"Find models" opens the site inside Plinth. Sign in there once and press the site's own print button:
the model lands in Plinth. To get the same in Chrome or Edge, open `chrome://extensions`, switch on
Developer mode, choose "Load unpacked" and pick the `extension` folder. The desktop app must be installed.

## Work on it

    cd web && npm ci && npm run dev      # interface on port 5199
    cargo run -p plinthd                 # engine on port 7337
    cargo test -p plinth-engine --lib    # tests

`docs/PLINTH_DOCS.txt` describes every part. The composer and model picker come from
[T3 Code](https://github.com/pingdotgg/t3code) (MIT).

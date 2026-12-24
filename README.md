# Plinth — AI-Powered 3D Printing Dashboard for Snapmaker

From an idea to a finished 3D print, for Snapmaker printers. Describe what you want, paste a link, or drop a file—Plinth builds, verifies, slices, and previews it before anything ever touches your build plate.

## What Plinth Does

- **Prompt-to-Print with Your Existing AI Subscriptions** — Uses the AI accounts you are already signed in to (**Claude**, **Codex**, **Antigravity**) through a composer and model picker built on [T3 Code](https://github.com/pingdotgg/t3code). No extra API bills required.
- **Automatic 3-Stage Quality Checks** — Every generated or imported model is checked three times before slicing:
  1. **Manifold / Solid** geometry verification
  2. **Printability** analysis (overhangs, wall thickness, bed adhesion)
  3. **18-Angle Visual Check & Auto-Repair** to catch and fix defects automatically
- **Optimize for What You Want** — Pick Mix, Save plastic, Save time, Strong or No optimization. The AI designs the part for it and picks the plastic, layers, walls and inside to match, from what is loaded in your printer.
- **Several Colours, Only the Ones You Have** — Plinth offers the spools loaded in your printer and nothing else. Let the AI colour parts of the design, or fill areas and brush spots on the model in 3D. Each colour prints from its own toolhead.
- **Bigger Than Your Printer** — Plinth knows the size of your printer. A model that does not fit is cut into parts with holes and matching pins, packed on as few plates as possible, and queued plate by plate.
- **See the Plate Before You Print** — The printer's camera shows up right where Plinth asks if the plate is empty (printers on your own network).
- **Real Device Sizes** — Ask for a stand or case for a current iPhone, Galaxy or Pixel, and it is built on the maker's own measurements.
- **Mandatory Preview & Approval Gate** — Nothing prints without your explicit sign-off. Inspect the sliced preview, approve the job, and confirm the build plate is clear before starting.
- **Live 3D Toolpath Progress & Countdown** — Watch your print progress in real time with a live 3D toolpath visualization and remaining-time countdown.
- **One-Click MakerWorld & Printables Import** — Browse and import models directly from Plinth's built-in browser ("Find models"), or install the included Chrome/Edge extension (`extension/` folder via `chrome://extensions` → Developer mode → *Load unpacked*) to send models straight from your browser.
- **Snapmaker LAN & Cloud Support** — Connect to your Snapmaker over LAN or Cloud, organize jobs with a drag-and-drop print queue, and iterate freely with full remix/edit history.
- **iOS & Android Companion Apps** — Control your printer and generate models from your phone. The companion apps proxy through your PC or Mac (enable *"Let other devices connect"* in Settings and scan the QR code), letting you use your desktop AI subscriptions on mobile.

## Download & Install

Grab the latest prebuilt installers and packages from the [**Releases page**](https://github.com/devity1234/plinth/releases):

- **Windows:** Download and run the `.exe` (NSIS) or `.msi` installer.
- **Linux:** Download the universal `.AppImage`, `.rpm` (Fedora/RHEL), or `.deb` (Ubuntu/Debian) package.
- **macOS:** Download the universal `.dmg` (Apple Silicon & Intel) and drag Plinth to Applications.
- **Android:** Download and install the `.apk` companion app.
- **iOS:** Sideload the `.ipa`, or open `ios/Plinth.xcodeproj` in Xcode 16+, select your signing team, and press Run.

> **First run:** Click **Install** on first launch to fetch Snapmaker Orca and the CAD kernel automatically. Blender is installed separately from [blender.org](https://www.blender.org).

## Development

```bash
cd web && npm ci && npm run dev      # Web UI on port 5199
cargo run -p plinthd                 # Headless engine on port 7337
cargo test -p plinth-engine --lib    # Run engine unit tests
```

To build a desktop bundle locally:

```bash
cd web && npm ci && cd ..
web/node_modules/.bin/tauri build
```

See `docs/PLINTH_DOCS.txt` for detailed architecture documentation.

## Open Source & License

Plinth is open-source software licensed under the [MIT License](LICENSE).

The composer and model picker are adapted from [T3 Code](https://github.com/pingdotgg/t3code) (MIT).

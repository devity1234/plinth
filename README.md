<h1><img src="web/public/icon.png" width="44" align="top" alt=""> Plinth</h1>

From an idea to a finished 3D print, for Snapmaker printers. Describe what you want, paste a link or drop a file. Plinth makes the model, checks it three times, slices it and shows you how it will print. Nothing prints until you say yes.

**[Website](https://devity1234.github.io/plinth/)** and **[gallery](https://devity1234.github.io/plinth/gallery/)** of things made with it, with their prompts.

![A coaster in the print preview, with every check passed](docs/pictures/preview.webp)

## Download

| Your device | File |
| --- | --- |
| **Windows** 10 or 11 | [Plinth-Windows-Setup.exe](https://github.com/devity1234/plinth/releases/latest/download/Plinth-Windows-Setup.exe) |
| **Mac** (Apple or Intel) | [Plinth-Mac.dmg](https://github.com/devity1234/plinth/releases/latest/download/Plinth-Mac.dmg) |
| **Ubuntu 24.04, Debian 13, Mint 22** or later | [Plinth-Linux-Ubuntu-Debian.deb](https://github.com/devity1234/plinth/releases/latest/download/Plinth-Linux-Ubuntu-Debian.deb) |
| **Fedora** 43 or newer | paste the line below |
| **Other Linux** | [Plinth-Linux.AppImage](https://github.com/devity1234/plinth/releases/latest/download/Plinth-Linux.AppImage) |
| **Android** 8 or newer | [Plinth-Android.apk](https://github.com/devity1234/plinth/releases/latest/download/Plinth-Android.apk) |
| **iPhone, iPad** | [Plinth-iPhone-unsigned.ipa](https://github.com/devity1234/plinth/releases/latest/download/Plinth-iPhone-unsigned.ipa) |

Fedora installs and updates with one line in the Terminal:

```bash
curl -fsSL https://github.com/devity1234/plinth/releases/latest/download/install-fedora.sh | bash
```

The apps are not signed by Microsoft or Apple, so your system asks once. [What to press](https://github.com/devity1234/plinth/releases/latest) is in the release notes.

### First start

1. Press **Connect** next to Claude, Codex or Antigravity and sign in. Plinth uses the subscription you already have; one is enough.
2. Press **Install both** to get Snapmaker Orca and the CAD kernel. For figures and other sculpted shapes, also install [Blender](https://www.blender.org).
3. Under **Printers**, add your Snapmaker, or the virtual printer to try things out.

## What it does

**Makes the model.** Pick the AI and how hard it thinks. It designs in CAD or Blender, knows the measurements of current iPhones, Galaxys and Pixels, and aims for what you care about: save plastic, save time, strong, or a mix. Change it later by saying what to change, or remix it into something new.

**Checks it three times.** Is it solid, can it be printed, and does it look right from every angle? What fails is repaired and checked again.

**Makes cases that fit.** For every iPhone from 14 to 18 Pro Max, Plinth knows the exact shape from Apple's own drawings. It builds the case around that and measures the room on every side.

**Builds in parts.** Large or complicated things are planned as parts that print clean and fit together, with a guide in 3D. Anything still too big for your printer is cut, with holes and matching pins.

![A 70 cm sword cut into three parts on one plate](docs/pictures/parts.webp)

**Uses only the colours you have.** Plinth offers the spools loaded in your printer and nothing else. Let the AI colour parts, or fill areas and brush spots yourself.

**Asks before it prints.** Watch the whole print in 3D first, approve it, and confirm that the plate is empty. On your own network the printer's camera shows you the plate.

![The camera picture at the question if the plate is empty](docs/pictures/plate.webp)

**Shows the print live.** Every line as it is laid, the layer, and the time left. The queue holds everything that comes next.

![A print in progress with the time left](docs/pictures/printing.webp)

**Finds models.** Browse MakerWorld and Printables inside Plinth, or add the [browser extension](https://github.com/devity1234/plinth/releases/latest/download/Plinth-Browser-Extension.zip) so their buttons send models straight to it. To add it, unpack it, open `chrome://extensions`, turn on Developer mode and press **Load unpacked**.

**Shares, if you want.** The gallery shows what people made, with the prompts. Print something from it, remix it, or send in your own.

**Comes with you.** The phone apps use your computer and its AI subscriptions. In Plinth on the computer, open **Settings**, turn on **Let other devices connect**, and pair. With several computers paired, the phone uses one that is on. Away from home it works through a private network such as Tailscale.

<p align="center"><img src="docs/pictures/phone-new.webp" width="270" alt="Plinth on a phone"> &nbsp; <img src="docs/pictures/phone-queue.webp" width="270" alt="The queue on a phone"></p>

## Printers

The Snapmaker U1, on your own network or through your Snapmaker account, and the Snapmaker 2.0 (A150, A250, A350) on your own network. The virtual printer needs no hardware.

## Build it yourself

```bash
cd web && npm ci && npm run dev      # the interface, on port 5199
cargo run -p plinthd                 # the engine without a window, on port 7337
cargo test -p plinth-engine --lib    # the tests of the engine
web/node_modules/.bin/tauri build    # the desktop app for your system
```

The phone apps are in `android/` (Gradle) and `ios/` (Xcode 16 or newer: pick your team and press Run). [docs/PLINTH_DOCS.txt](docs/PLINTH_DOCS.txt) explains every part.

## License

[MIT](LICENSE). The composer and the model picker are adapted from [T3 Code](https://github.com/pingdotgg/t3code) (MIT). Plinth is not made by or connected to Snapmaker.

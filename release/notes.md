From an idea to a finished 3D print, for Snapmaker printers.

## Download

| Your device | File |
| --- | --- |
| **Windows** 10 or 11 | [Plinth-Windows-Setup.exe](@FILES@/Plinth-Windows-Setup.exe) |
| **Mac** (Apple or Intel) | [Plinth-Mac.dmg](@FILES@/Plinth-Mac.dmg) |
| **Ubuntu 24.04, Debian 13, Mint 22** or later | [Plinth-Linux-Ubuntu-Debian.deb](@FILES@/Plinth-Linux-Ubuntu-Debian.deb) |
| **Fedora** 43 or newer | paste the line below, or [Plinth-Linux-Fedora.rpm](@FILES@/Plinth-Linux-Fedora.rpm) |
| **Other Linux** | [Plinth-Linux.AppImage](@FILES@/Plinth-Linux.AppImage) |
| **Android** 8 or newer | [Plinth-Android.apk](@FILES@/Plinth-Android.apk) |
| **iPhone, iPad** | [Plinth-iPhone-unsigned.ipa](@FILES@/Plinth-iPhone-unsigned.ipa) |

```
curl -fsSL https://github.com/devity1234/plinth/releases/latest/download/install-fedora.sh | bash
```

The phone apps need Plinth on a computer: there, open **Settings**, turn on **Let other devices connect**, and pair.

### The first time you open it

These apps are not signed by Microsoft or Apple, so your system asks once.

- **Windows** says "Windows protected your PC". Press **More info**, then **Run anyway**.
- **Mac** refuses the first time. Open **System Settings, Privacy & Security**, scroll down and press **Open Anyway**.
- **Android** asks if your browser may install apps. Allow it for this file.
- **iPhone** only takes it through a sideloading tool such as [AltStore](https://altstore.io) or [Sideloadly](https://sideloadly.io), with your own Apple ID. Or open `ios/Plinth.xcodeproj` in Xcode and press Run.

## What is new

- **Phone cases that fit.** Plinth knows the exact shape of every iPhone from 14 to 18 Pro Max, from Apple's own drawings. It builds the case around that shape, then measures the room around the phone on every side. Print a **fit test** first: only the rim, with little plastic.
- **Builds in parts.** For something large or complicated, the AI plans named parts that print flat and clean and fit together. Print them plate by plate, and follow the steps in 3D to put them together.
- **Supports that come off by hand.** Plinth picks the gap, pattern and kind of support for your plastic and your model, and the AI designs so that fewer are needed.
- **A public gallery.** [See what others made](https://devity1234.github.io/plinth/gallery/), with the prompts, print it or remix it, and send in your own.
- **It updates itself.** From this version on, one press installs the next one.
- **Messages.** Your computer, and your phone if you like, tell you when a print is done or waits for you.
- **An eye on the print.** If you turn it on, your AI looks through the printer's camera now and then, and pauses a print that has clearly gone wrong.
- **Nothing gets lost.** Save all your designs in one file and bring them back on another computer. Designs also survive a crash or a power cut.
- **Safer.** "The plate is empty" counts for one print only, and a new pairing code locks out old phones.

**Coming from 0.4.0 or older?** Download it once more from the table above. After that, Plinth does it for you.

Every app here was installed, opened and used on its own system before it was published, the phone apps on simulated phones. `SHA256SUMS.txt` lists the checksums.

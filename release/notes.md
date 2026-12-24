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

- **Big models come in parts.** Plinth knows the size of your printer. What does not fit is cut, gets holes and matching pins, and is packed on as few plates as possible. You confirm an empty plate before each one.
- **The camera at the plate question.** See the plate right where Plinth asks if it is empty, for printers on your own network.
- **Only the colours you have.** Plinth offers the spools loaded in your printer. Use several in one print: let the AI colour parts, fill areas, or brush spots on the model.
- **Smoother.** The 3D view and the print preview draw much less, also for very large prints.
- **Goals.** Pick save plastic, save time, strong or a mix, and the AI designs and slices for it.
- **Phones use any computer that is on.** Pair several, and the app finds one that answers.

Every app here was installed, opened and used on its own system before it was published, the phone apps on simulated phones. `SHA256SUMS.txt` lists the checksums.

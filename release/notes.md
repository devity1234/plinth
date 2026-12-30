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

- **1:1 Multi-Sensor 3D Scanner (iPhone & Android).** Scan real physical objects or areas (like an engine bay) directly in the iPhone and Android apps using every available sensor: RealityKit Object Capture, ARKit LiDAR depth/confidence/mesh, TrueDepth close-range macro, ARCore Raw Depth / ToF, CameraX fallback, and 100–200 Hz IMU motion-blur & gravity gating.
- **Live 3D progress & coverage radar.** Watch what you have scanned so far render live over the camera with a 0–100% completeness bar, hemisphere coverage radar, underside flip pass, and live non-blocking coaching from your connected AI subscription (Antigravity, Claude, or Codex).
- **Caliper 1:1 scale lock & three scan-to-model modes.** Pick two points on the 3D scan and enter a real caliper measurement in mm to lock exact scale. Send over LAN, Tailscale, or an expiring HTTPS web upload link to Plinth as a **1:1 Exact Cleaned Clone**, **1:1 Smooth CAD Rebuild**, or **Design Around Scan** mating part.
- **1:1 Metrology Audit & 3D Deviation Heatmap.** Plinth fuses raw depth with TSDF + feature-preserving Taubin cleanup, audits the final STL against the frozen reference scan with bidirectional BVH surface deviation (Mean, P95, Max Hausdorff, ΔX/ΔY/ΔZ, volume Δ, rigid ICP diagnostic), feeds deviations back into the AI repair loop, and renders a toggleable millimeter deviation heatmap right in Studio's 3D viewer.
- **Phone cases that fit, multi-part builds, public gallery, self-updating, and safer printing** — everything from 0.5.0 included.

**Coming from 0.4.0 or older?** Download it once more from the table above. After that, Plinth does it for you.

Every app here was installed, opened and used on its own system before it was published, the phone apps on simulated phones. `SHA256SUMS.txt` lists the checksums.

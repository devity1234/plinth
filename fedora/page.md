# Plinth for Fedora

From an idea to a finished 3D print, for Snapmaker printers.

**Install or update.** Open Terminal, paste this line and press Enter:

```
curl -fsSL @FROM@/install.sh | bash
```

It asks for your password once, then Plinth opens. You also find it in your apps.

**First start**

1. Press **Connect** next to Claude, Codex or Antigravity and sign in on the page that opens. Use your own subscription; one is enough.
2. Press **Install both** to get Snapmaker Orca and the CAD kernel.
3. Under Printers, add your Snapmaker, or the virtual printer to try things out.

Nothing prints until you approve it and confirm that the plate is empty.

Needs Fedora 43 or newer on a 64-bit Intel or AMD computer. To remove it: `sudo dnf remove plinth`

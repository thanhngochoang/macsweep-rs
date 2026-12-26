**New in 0.9.2**

- Same features as 0.9.1. From this version on, GitHub Actions tests and builds the app from the public source.

**Install:** needs macOS 13 or later on Apple silicon.

1. Open the `.dmg` and drag `MacSweep AI.app` onto the Applications shortcut.
2. The app is not notarized by Apple, so macOS blocks the first launch. To allow it, run this once in Terminal:

   ```bash
   xattr -dr com.apple.quarantine "/Applications/MacSweep AI.app"
   ```

   Without Terminal: open the app once, then allow it in System Settings → Privacy & Security → Open Anyway.

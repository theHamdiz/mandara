# Lock screen and Mandara Login

## Widgets on login and lock screens

Open **Studio → Login & Lock Screens → Login → Layout → Widgets** to add a public
decoration to Mandara Login. Choose **Add a widget** to open the gallery.
Its **Copy from desktop** section appears when an eligible desktop widget
exists; use it to keep that widget's appearance and position. Expand a
placed widget to change its anchor, offsets, scale or opacity. Use
**Apply to login screen** when the draft is ready.

The same editor is under **Studio → Login & Lock Screens → Lock → Widgets** for
Mandara's native locker. On KWin, Plasma's secure locker owns that screen;
Studio explains the limitation and leaves the custom lock editor disabled.
Login widgets remain available through Mandara Login.

Clocks, calendars without events, weather, world clocks, countdowns,
progress, sky, text and shape decorations, and palette swatches are
eligible. The copies are independent of the desktop. Notes, messages,
account feeds, personal pictures and widget actions are excluded. Both
collections start empty, and the authentication controls stay above them.
Copied countdowns use the next New Year, without their desktop title or
private date. World clocks without a city list use the public default cities.

Weather has its own **Public weather location** choice. The editor shows
the coordinates before **Use this location publicly**; adding a widget
does not copy the desktop's location. The public configuration permits
forecast requests only for visible weather widgets or a day-block clock
with its weather caption enabled. Studio previews
stay offline, including **Preview full screen**, and show the unavailable
state until a real screen fetches data. Remove the location to stop those
requests.

Widgets reuse their desktop painters, with cached rendering away from the
authentication thread. Their clocks refresh when the displayed time
changes; an empty collection starts no painter or weather service.

<table>
<tr>
<td width="33%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/greeter-light.webp"/><img src="screenshots/greeter.webp" alt="Mandara Login in its Mandara design: a big clock, the avatar and a glass password field floating over glossy coral, violet and gold ribbons, with the Mandara emblem above the keyboard pill" width="100%"/></picture><br/><sub><b>Mandara Login</b>, the login manager: the <b>Mandara</b> design</sub></td>
<td width="33%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/greeter-midnight-light.webp"/><img src="screenshots/greeter-midnight.webp" alt="Mandara Login in its Midnight card design: a quiet clock over one outlined card with the user, password and session, in midnight navy and citrine" width="100%"/></picture><br/><sub>The <b>Midnight card</b> design</sub></td>
<td width="33%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/greeter-material-you-light.webp"/><img src="screenshots/greeter-material-you.webp" alt="Mandara Login in its Material You design: a big stacked clock and a tonal card with the scalloped avatar, a filled password field, a round sign-in button and a session chip, in colours from the wallpaper" width="100%"/></picture><br/><sub>The <b>Material You</b> design</sub></td>
</tr>
<tr>
<td width="33%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/greeter-ghostline-light.webp"/><img src="screenshots/greeter-ghostline.webp" alt="Mandara Login in its Ghostline design: a bracketed wireframe sign-in panel on the left with live readouts and a terminal password line, and a thin stacked clock beside a ruler of the day on the right, on graphite" width="100%"/></picture><br/><sub>The <b>Ghostline</b> design</sub></td>
<td width="33%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/greeter-chrome-halo-light.webp"/><img src="screenshots/greeter-chrome-halo.webp" alt="Mandara Login in its Chrome Halo design: a light clock inside a luminous ring of iridescent arcs on the left, and a double-bezel sign-in module with a pill button on the right, on deep ink" width="100%"/></picture><br/><sub>The <b>Chrome Halo</b> design</sub></td>
<td width="33%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/greeter-meridian-light.webp"/><img src="screenshots/greeter-meridian.webp" alt="Mandara Login in its Meridian design: the name and the typed characters on one hairline across a calm field, over enormous faint numerals" width="100%"/></picture><br/><sub>The <b>Meridian</b> design, light or dark</sub></td>
</tr>
</table>

<table>
<tr>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/lock-screen-light.webp"/><img src="screenshots/lock-screen.webp" alt="The lock screen in its Mandara design: the date, a big clock, the avatar and the glass password field over blurred coral, violet and gold ribbons" width="100%"/></picture><br/><sub><b>Lock screen</b>: the <b>Mandara</b> design</sub></td>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/lock-screen-material-you-light.webp"/><img src="screenshots/lock-screen-material-you.webp" alt="The lock screen in its Material You design: the date, a big stacked clock, and a tonal card with the scalloped avatar, a filled password field and a round button over blurred blue and teal ribbons" width="100%"/></picture><br/><sub>The <b>Material You</b> design</sub></td>
</tr>
</table>

- **Mandara Login** is a complete login manager: a
  [greetd](https://sr.ht/~kennylevinsen/greetd/) greeter in the same binary.
  Backgrounds are AV1 video clips it decodes itself (no ffmpeg or
  GStreamer), a slow-zoom slideshow or a generated OKLCH aurora. It has a
  rolling clock, springy entrances, a breathing avatar ring, typing ripples,
  a shake on a wrong password and a cinematic zoom into your session.
- **Design it in Studio**: drag every element on a live, smooth preview in
  Studio → Login & Lock Screens → Login (below), or start from one of six looks: Mandara,
  Midnight card, Material You, Ghostline, Chrome Halo or Meridian.
- **Try it safely**: `mandara greeter --demo` runs it on your session
  without logging you out. `sudo mandara greeter install` prints its plan,
  keeps backups and switches display managers only when you add `--apply`.
  → [docs/login-manager.md](login-manager.md)
- **Your login screen by default**: the installer asks once, installs
  greetd and cage, and switches to Mandara Login with a backup
  (`--no-greeter` skips it; undo with `sudo mandara greeter restore latest --apply`).
  `mandara uninstall` brings back the login screen you had before.
- **Switch login screens any time**: Studio → Login & Lock Screens → Login → **Login
  manager** lists Mandara Login, tuigreet, ReGreet, gtkgreet, nwg-hello,
  QtGreet, agreety, SDDM, GDM, LightDM, Ly and LXDM. One that isn't installed
  gets **Install & use**, which installs it with what it needs (greetd, cage,
  LightDM's greeter) through your package manager, then switches. From a
  terminal: `mandara greeter list` and `sudo mandara greeter use <name>
  --apply --install`.
  Every switch prints its plan first, changes only greetd's `command` line or
  `display-manager.service`, keeps timestamped backups and never stops your
  running session: it takes effect at the next boot.
- **Keyring unlock prompts**: Mandara is gnome-keyring's system prompter,
  so unlocking a keyring or choosing a new keyring's password opens a native
  Mandara dialog (show / hide, Caps Lock hint, strength meter, "unlock
  automatically" choice) instead of a separate GTK window. The password
  reaches gnome-keyring through gcr's encrypted secret exchange, never in
  clear text on the bus. If GNOME Shell or another prompter is already
  running, Mandara waits its turn; turn it off in Studio → General, and
  preview it with `mandara msg keyring-prompt demo`.
- **Keyrings unlock at login**: with Mandara Login,
  `sudo mandara greeter keyring-unlock --apply` (or Studio → General →
  Keyrings & passwords) adds the GNOME Keyring and KWallet PAM modules to
  greetd's login rules, only the ones installed, between clear markers and
  with a backup (`--remove` undoes it). A password login then opens your
  keyrings with no prompt at all. It doesn't apply to autologin, and each
  keyring's password must match your login password.
- **KeePassXC**: unlock a database in Mandara's own dialog (database picker,
  key file, Caps Lock hint) from quick settings, the launcher or
  `mandara msg keepassxc unlock`, optionally asked once at login. Mandara
  confirms the database really unlocked. The password reaches KeePassXC in
  clear text on your session bus (only your own programs can read it), and
  databases protected by a hardware key open in KeePassXC's own window.
- **Lock screen**: `ext-session-lock-v1` on every display, your password
  checked through PAM, a big clock, avatar, now playing, weather,
  notification count and battery, with classic, stacked or compact layouts
  and black secondary displays for OLED care. Studio → Login & Lock Screens → Lock →
  **Design** (`lock.design`) offers **Mandara**, **Midnight card**, **Material
  You**, **Ghostline**, **Chrome Halo** and **Meridian**. In the Material 3 design
  language it is Material You until you pick one. Material You brings colours from your wallpaper, a big stacked clock whose weight grows
  as the screen appears, weather, music and notifications as tonal chips, and
  a tonal card with your picture in a scalloped shape, a filled password field
  and a round button beside it that squares off and shows Material's loading
  shape while the password is checked. Anything that runs
  `loginctl lock-session` locks it; preview it with `mandara lock --demo`.
  The lock goes up first (plain black) and the look follows once it is
  loaded. A password check that hangs is given up on after 30 seconds, or
  at once with Esc. Live PAM messages appear while checking, and multi-step
  prompts (such as one-time codes or fallback password prompts) hand control
  cleanly to the input field; an unanswered prompt is given up on after two
  minutes without a key press and returns to the normal field. A lock screen
  that keeps crashing is replaced by a bare
  one with the default look; if even that fails the session stays locked and
  `mandara msg lock` from a TTY starts a new one.
- **Fingerprint unlock**: with fprintd running, a finger enrolled
  (`fprintd-enroll`) and the fingerprint service below installed, the lock
  screen shows a fingerprint in place of the password field and waits for your
  finger. On a match your accent colours run through its glass lines like liquid and
  the screen opens; on a miss they fill with red, and after the reader's last try the
  password field takes over. The button under it (or Tab) switches to the
  password and back, and typing goes to the password field by itself. The two
  are separate PAM services checked side by side, so a typed password never
  waits for the reader, and a finger on the reader still unlocks while the
  password field is shown. Scanning pauses while the displays are off, and
  rests after about ten minutes without a touch until you move the pointer or
  press a key. `mandara lock --demo` previews it without the reader: Enter
  shows a miss, Enter again a match.

  The NixOS module sets the service up when `services.fprintd.enable` is on.
  Elsewhere, create `/etc/pam.d/mandara-lock-fingerprint` with:

  ```
  #%PAM-1.0
  auth     required  pam_fprintd.so
  account  required  pam_permit.so
  ```

  Keep password modules out of that file, and `pam_fprintd` out of
  `/etc/pam.d/mandara-lock` and what it includes: PAM asks one module after the
  other, so a typed password would wait for the reader. Studio's **Lock PAM
  stack** card says which services are in place.
- **Biometric & passwordless unlock**: Studio → Login & Lock Screens → Lock →
  **Unlock** (`lock.biometric_trigger`) controls when Mandara Lock starts a
  passwordless PAM attempt (for modules such as `pam_fprintd`, `pam_u2f`,
  `pam_howdy` or `pam_gaze`):
  - **`auto`** (default): shows the fingerprint first and scans while the
    displays are on, where the `mandara-lock-fingerprint` service is installed;
    elsewhere the same as `off`.
  - **`off`**: no fingerprint, and pressing Enter on an empty field does nothing and
    never calls PAM.
  - **`on-enter`**: pressing Enter on an empty field starts a passwordless
    PAM check.
  - **`on-wake`**: starts disarmed when the screen first locks (so locking at
    your desk never immediately unlocks again), arms only after a suspend or
    display-off event, and runs at most one automatic passwordless check when
    waking from suspend or when displays turn back on (plus manual empty-Enter
    retry). Starting to type always cancels an in-progress scan without losing
    keystrokes, and an in-progress password or active PAM prompt is never
    interrupted.
  - With the fingerprint service installed, `on-enter` and `on-wake` start
    with the password field and show the fingerprint for one scan at those
    moments, or when you press its button.
  - Mandara Lock uses `/etc/pam.d/mandara-lock` (or `/usr/lib/pam.d/mandara-lock`
    on Linux, `/usr/local/etc/pam.d/mandara-lock` on FreeBSD) when present,
    falling back to `login`. Studio → Login & Lock Screens → Lock includes a
    read-only **Lock PAM stack** card showing which service file is active and
    whether a biometric or passwordless module was detected; Mandara never
    modifies `/etc/pam.d/`.
- **Password symbols**: on both screens each typed character defaults to
  popping in as one of ten small soft shapes after Material 3's expressive
  shape set (circle, rounded square, triangle, diamond, pentagon, arch,
  semicircle, oval, scalloped cookie and four-leaf clover), holding briefly,
  and morphing smoothly into a dot (`lock.password_symbols = "shapes-to-dots"`
  and greeter `[password].mask = "shapes-to-dots"`, with configurable hold
  times `lock.password_shape_ms` / `[password].shape_hold_ms`); you can also
  keep permanent shapes (`"shapes"`) or plain dots (`"dots"`) in Studio →
  Login & Lock Screens → Login → **Hide typing as** and Lock → **Password symbols**.
  A shape depends only on the character's position and a random seed renewed
  with each attempt, never on the character, and neighbours never match.
  Symbols start at the field's start edge (the right edge in right-to-left
  languages) and keep their places while you type or delete; a full field
  scrolls by one so the newest stays visible. Reduced motion skips the pop,
  morph and fade.
- **Lock screen customization**: Studio → Login & Lock Screens → Lock lets
  you tune clock size (`lock.clock_scale`) and tint (`lock.clock_color`:
  theme text, accent, OKLCH accent gradient or muted), corner vignette
  (`lock.vignette`), password field style (`lock.field_style`: glass pill,
  solid pill, outlined or underline), width (`lock.field_width`) and
  placeholder (`lock.prompt_text`), avatar silhouette (`lock.avatar_shape`:
  circle, squircle, rounded square or scalloped) and a custom greeting
  (`lock.greeting`, supporting `{user}` for your display name).

<p align="center">
  <picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-login-light.webp"/><img src="screenshots/studio-login.webp" alt="Studio: the Login and Lock Screens page with a live preview of the login screen, the Try it buttons and the first of the six Looks: Mandara, Midnight card and Material You" width="100%"/></picture>
  <br/>
  <sub>Studio → Login & Lock Screens → Login: the designer with a live preview.</sub>
</p>

On **Plasma Wayland / KWin**, lock requests use Plasma’s secure locker.
Mandara waits for its confirmation before reporting a successful lock; the
Mandara lock-screen preview is still available. KWin does not expose the
lock-surface protocol used by Mandara’s own locker.

Public Hijri dates change at local midnight. These screens do not read your
private prayer location or sunset adjustments.

## Lock screen designs

The four additional designs below use the same presets as Login. Each screen
keeps its own selection and background. Designs with a fixed clock layout explain
that in the clock settings; Meridian uses a name and password line without an avatar.

<table>
<tr>
<td width="50%"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/lock-midnight-card-light.webp"/><img src="screenshots/lock-midnight-card.webp" alt="Midnight card lock screen: a quiet clock above an outlined navy card" width="100%"/></picture><br/><sub>Midnight card</sub></td>
<td width="50%"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/lock-ghostline-light.webp"/><img src="screenshots/lock-ghostline.webp" alt="Ghostline lock screen: a wireframe card on the left and cyan ruler clock on the right" width="100%"/></picture><br/><sub>Ghostline</sub></td>
</tr>
<tr>
<td width="50%"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/lock-chrome-halo-light.webp"/><img src="screenshots/lock-chrome-halo.webp" alt="Chrome Halo lock screen: a luminous clock ring and a bezel card" width="100%"/></picture><br/><sub>Chrome Halo</sub></td>
<td width="50%"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/lock-meridian-light.webp"/><img src="screenshots/lock-meridian.webp" alt="Meridian lock screen: name and password on one hairline over a blurred sunset sea" width="100%"/></picture><br/><sub>Meridian</sub></td>
</tr>
</table>

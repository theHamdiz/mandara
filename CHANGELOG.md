# Changelog

What changed in each Mandara release, written for the people who use it.
Newest first. `mandara changelog` prints it in a terminal, and Studio →
About → What's new shows it too.

## Unreleased

Change your Look, and the desktop rearranges itself: every item flies to its new place.

### New

- **A desktop that rearranges itself.** Another Look, another edge for the bar,
  another layout: the bar's items fly to their new places, rows fold into
  columns, clocks turn into each other on the way, widgets glide, and what goes
  sinks out of sight. Every way is worked out from where things are on your
  screen, in your own motion preset. Change your mind halfway and it all
  goes on from where it is. See [Changing the arrangement](docs/motion.md#changing-the-arrangement).

### Fixed

- **Fonts left to do are counted right.** Close Studio just as a font is done, and
  the message no longer counts that font too.

## 0.92.0 — 2027-01-02

The launcher learns how you search and runs several actions behind one keyword.
The look maker speaks every design language and leaves alone what you want to keep.
Material 3 has bold headlines, and desktop widgets made of shapes and waves.

### New

- **Expressive widgets on the desktop.** The system monitor as a stack of pills
  that fill up, or as one huge reading. The weather on two overlapping shapes. A
  track card with a wavy line and a shaped play button, a focus timer whose ring
  is a wave, and clock digits in two tones. Material 3 gives the widgets you have
  its pills, waves and two tones by itself, and no widget takes more room for it.
  In every design language you can pick each of them under Studio → Desktop.
- **Made looks in every design language.** Ask the look maker for Mandara, liquid
  glass or Material 3, or let it surprise you. Each of its 25 art styles now has
  three ways to look: clear, frosted, prism, milk or lens glass with light clocks,
  or tonal plates with shaped clocks and connected buttons. Styles also borrow a
  scene, a clock or a typeface from each other, so far more desktops come out.
- **Keep what you like.** *What should it bring?* in the look maker switches off its
  desktop widgets or its bars, and yours stay exactly as they are, in the preview
  too. It also leaves out drawn shapes if you don't want any.
- **Launcher workflows.** Put several actions behind one keyword: open an app, go
  to an address, read what a program prints, copy it, pause, show a notification
  or run a Mandara command. Type the keyword and your words, and each step can
  use them, the clipboard, or what the last command or program answered. Build them in
  Studio → Launcher → Apps, where a few ready-made ones wait for you.
  The skills you had are workflows now and work as before.
- **Time, dates and money.** `time in tokyo`, `3pm london to cairo`, `days until
  25 dec`, `in 3 weeks` and `25 usd to egp` are answered on the same card, in
  Arabic too. Exchange rates are fetched only when you ask for them.
- **A launcher that learns your words.** What you choose for `fi` comes first the
  next time. Initials work (`vsc`), a slip of the finger still finds the app, and
  so does a name typed with the Arabic layout on.
- **Prefixes as chips.** The empty search field shows what a search can start
  with (`=` for sums, `@` for windows, `:` for emoji and the others) as small
  chips you can click. Type one and it becomes a chip in the field, and so does
  a workflow's keyword. They glide in and out, and keep still with reduced motion.

### Improved

- **Material 3 speaks up.** Headlines, large numerals and clocks are set in a heavy,
  wide cut of Google Sans Flex, and each Studio page is headed by its icon on a
  shape. Arabic stays in Alexandria, just as bold.

### Fixed

- **Desktop widgets keep their size when you change the design language.** The
  cards that Material 3 and Liquid glass put around a widget fit inside its place
  on the desktop, so widgets no longer grow into each other, and they are exactly
  as before when you go back.
- **The three buttons under a panel match the panel.** Under the music panel they
  take the cover's colors instead of a plain background.
- **Readable bars in Liquid glass.** Looks whose bar items have a background of
  their own no longer turn into white blocks in a dark theme.
- **Slash commands in Studio fit their row.** The short word no longer covers the
  name beside it, or sticks out of the card in right-to-left languages.
- **Latin words in a right-to-left launcher** are typed next to the search icon,
  like Arabic ones, instead of at the far side of the field.

## 0.91.0 — 2027-01-02

The launcher answers you: sums, units, colors and your system, each on a card of
its own.

### New

- **Answers above the results.** Type `10 km to mi`, `72 f`, `#3a86ff`, `0xff` or
  a sum, and the launcher shows the answer on a large card, with other ways to
  write it under it. Enter copies it; a click on another value copies that one.
  It works in every launcher look and design language, and in Arabic too.
- **`fetch` in the launcher.** `fetch`, `fastfetch` or `neofetch` shows your
  system with its logo, packages, processor, graphics, memory and disk, and stays
  as long as you need it. Enter copies it as text.

## 0.90.1 — 2027-01-02

Buttons that appear under the pointer are made of glass too, in every panel and
in Studio.

### Fixed

- **Buttons that show up on hover follow Liquid glass.** The actions on a
  clipboard entry sit on a small piece of frosted glass that softens the text
  behind it, and the icon buttons in lists, headers and cards light up as glass
  under the pointer instead of turning into a flat gray disc: to-dos, notes,
  ports, containers, processes, clocks, notifications, the shelf and the rest.
- **The same in Studio**, for its remove, hide, reset, play and close buttons,
  its chips and the button on each wallpaper.
- **In Material 3**, the actions on a clipboard entry stand out from the row they
  are on.

## 0.90.0 — 2027-01-02

Material 3 is calmer and more compact, its main menu has a proper rail, and
Liquid glass is easier to read.

### Improved

- **A slimmer Material 3 bar.** It is 36 px high instead of 44, with smaller
  buttons and icons in one style, and the workspaces sit in one quiet strip with
  only the open one filled. If you already use Material 3, your bar follows;
  sizes you set yourself stay.
- **Material 3's main menu is redrawn.** Its rail has a surface of its own, lines
  up with the page, and can again be as tall as the panel (Studio → Bars → Rail
  height). Cards, switches and sliders line up with each other, in right-to-left
  languages too.
- **Smaller Material 3 controls everywhere.** Buttons, lists, switches, tiles,
  tabs, menus, fields and headings take less room in every panel, so more labels
  fit without being cut off.
- **Calmer Material 3 colors.** What there is most of wears a quiet shade of your
  theme's main color, and its second accent is kept for small touches. Light
  cards are lighter.
- **Softer edges on Liquid glass.** Cards, tiles and panels catch less light on
  their rim, and the chosen app in the launcher lies under a soft veil instead of
  a gray box.

### Fixed

- **Text on Liquid glass stays readable** in the launcher, its search field, the
  menus, the dock, the window switcher, the power menu and the shelf, over any
  wallpaper and above all in the light theme.
- **Studio's window buttons match in Material 3**, with crisp outlines instead of
  a solid block, and a maximized Studio shows a restore button in every style. On
  MangoWM, minimize and maximize now work instead of being grayed out.
- **Rows in the shelf's list are as wide as the list** again.

## 0.89.0 — 2027-01-01

Plugins can now ask you for a file, a part of the screen, your camera or what
you copied, and get only what you pick. Typing works in floating panels.

### New

- **Plugins can use what you hand them.** With your permission, a plugin may ask
  for a file, a part of the screen or the picture you copied. You choose in
  Mandara's own picker or your desktop's file dialog, and the plugin gets that
  and nothing else: no folder, no path, nothing you left out. It can save a file
  for you too, where you say.
- **Plugins can use the camera while you watch.** You start it with a click. It
  runs only while the plugin shows you what the camera sees, and stops when you
  close the panel, cover it or lock the screen.
- **Plugins can read QR codes** on any of these, and show and copy pictures they
  make themselves.
- **Better text boxes for plugins.** They can have several lines, a limit with a
  counter, and an error under them that says what is wrong.
- **An example to start from.** `code-scanner` reads QR codes from the screen, a
  file, the camera or the clipboard, and makes new ones. PLUGINS.md explains
  every part.

### Improved

- **Tall plugin panels scroll.** What didn't fit was drawn over the plugin's
  name at the bottom.
- **Icons on a plugin's accent buttons are easy to see.** They take the color of
  the button's text.

### Fixed

- **You can type in a floating panel.** Clicking a text box there, in Notes for
  one, never gave it the keyboard.
- **A plugin allowed to read the clipboard always can.** It found nothing while
  another window had the keyboard.
- **A very long or very wide picture no longer takes lots of memory** when it is
  shown as a small cover, in the clipboard history, the news or a plugin.

## 0.88.1 — 2027-01-01

On niri, a press on the bar lands where you aimed, and floating windows can be
recorded.

### Fixed

- **On niri, a click on the bar stays where you aimed.** Pressing the bar takes
  the keyboard from your window for a moment. Its title vanished then, and what
  stood next to it moved away from under the pointer. The title now stays, and
  whatever asks for the active window, such as recording it, still finds it.
  Thanks to @fouc3.
- **On niri, a floating or fullscreen window can be recorded.** Recording the
  window in focus always failed there. niri doesn't say where its tiled windows
  are, so for those Mandara now tells you to record a region or the screen
  instead. Thanks to @fouc3.
- **A recording that can't start says so.** It was announced as a failed
  screenshot. Thanks to @fouc3.

## 0.88.0 — 2027-01-01

A click in the notification center opens the conversation it is about, and more
of your icon theme shows up.

### Improved

- **Icons are found faster.** With large icon themes, finding one took a fraction
  of the time it did in a test, as empty folders are no longer searched.
- **The music card's progress moves evenly on short tracks.** It moved once a
  second, a visible jump when a track lasts a minute or two. It now moves a pixel
  at a time. Longer songs still redraw once a second. Thanks to @fouc3.

### Fixed

- **A click in the notification center opens the message.** Once its popup was
  gone, a click there could start the app a second time, QQ for one. The app now
  opens the conversation itself, and the buttons on a card keep working too,
  until you or the app dismiss it. Apps that ask for a fixed time still get it.
  Thanks to @fouc3.
- **Your icon theme's other folders count too.** Mandara looked for icons in the
  usual folders only and took another theme's, or none, for the rest, such as
  Papirus's *panel* icons. It now goes by the folders a theme has and the ones it
  declares. Thanks to @THMonster.
- **A window goes by its own app's name and icon.** With a second Firefox
  launcher of your own, for a private profile say, the bar could call every
  Firefox window by that one's name. An app's own entry now comes first
  everywhere, and where several fit equally, the choice is always the same.
  Thanks to @fouc3.

## 0.87.0 — 2027-01-01

Mandara now speaks three design languages: its own, liquid glass and Material 3.
Each covers bars, the dock, panels, the launcher, menus, notifications, desktop
widgets, Studio and every plugin. Messages in panels are easier to read in all
three, and the weather's clouds are softer. Nothing else changes until you pick
one.

### New

- **A design language for everything.** Studio → Themes opens with a choice of
  what everything Mandara draws is made of: its own surfaces, liquid glass or
  Material 3. Plugins follow it too, yours and the ones that come with Mandara.
  Switching back leaves your other choices as they were.
- **Material 3.** Tonal surfaces, smooth shapes, sliding tabs, connected buttons,
  Material's switches, sliders, lists, menus and dialogs, with Google Sans Flex
  and Material Symbols built in. It takes its colors from your theme or your
  wallpaper, light and dark.
- **Liquid glass.** Bars, the dock, panels, the launcher, menus, notifications
  and Studio can be clear glass over your wallpaper, with a rim that bends it
  and catches the light. Desktop widgets and the desktop's own menu follow. The
  mark of a tab or a choice becomes a drop that flows to the one you pick, and
  slider knobs and switches lift off while they move and bend what they pass
  over. Text stays readable on any wallpaper. Choose how far it bends, splits
  colors, shines and frosts under the choice. Some of the looks Mandara makes
  for you now use it.
- **Buttons of your own on the bar.** Studio → Bars → Items → *Your buttons*
  makes a button that runs a program or opens a small menu of your programs and
  Mandara's shortcuts. Give it a name and an icon and drag it anywhere on a bar
  or a regular sidebar. Thanks to @lezer90, whose
  [pull request](https://github.com/theHamdiz/mandara/pull/639) had the idea.
- **One bar item can stand out, or step back.** Studio → Bars → Appearance →
  *Single items* gives any item a capsule color of its own, no capsule at all, or
  a larger or smaller icon. Also an idea from @lezer90.
- **The main menu is yours to arrange.** Studio → Bars → Drop-down panels
  reorders and hides the tiles of Apps & tools, adds your own programs to them,
  and hides the Home cards you don't use. A third idea from @lezer90.

### Improved

- **Less work for the graphics card.** Mandara's bar and its panels lie on a
  clear surface as large as the display, and each change, even the clock's, had
  the compositor put the whole screen together again. Where the graphics driver
  takes it, Mandara now tells it which parts changed. In a test at 2560 × 1440
  the compositor's graphics time fell by more than half while panels opened and
  closed, and further when idle.
- **Messages you can read and act on.** When something goes wrong in a panel or
  in Studio, a calm card says what happened in plain words, with a button to try
  again where that helps. A server that isn't running or a missing keyring is
  named as such.
- **Softer weather.** Clouds are round and soft, and the sky is a little darker
  behind its words.
- **Smooth shapes.** Cookies, flowers, suns and arches behind icons are drawn as
  one clean outline, also on a see-through bar.
- **Choosing a language in Translator** is clearer: from on one side, to on the
  other.
- **One search field everywhere.** Searching your applications, notes, fonts,
  plugins, icons and more now happens in the same field: a magnifier, a button
  that clears it, and a hint that stays until you type. The applications folder's
  search box had no frame at all.
- **Progress rings drawn anew.** Rings have round ends and a small gap before the
  part that is left, and the *Wavy* ones carry an even wave.
- **Whole messages in Studio.** A long answer from a tool, a compiler say, is no
  longer cut after a few lines.

### Fixed

- **Studio's desktop widget preview matches your display.** It has the shape of
  your own display instead of always 16:9, keeps clear of your bars as the
  desktop does, and shows cards such as Now playing where they stand, so you can
  move them there too. A widget dropped on the preview now lands in that place
  on the desktop. With several displays, it shows the one the selected widget is
  on. Thanks to @fouc3.
- **Moving the depth clock by command works at once.** Setting the desktop's
  widgets with `mandara msg config set` left the large clock where it was until
  the next start.

### Under the hood

- Windows that show the same large picture share one copy of it in video memory.
- Measured at 2560×1440: the new designs leave Mandara's own look as light as it
  was. Liquid glass takes about 6 MB more memory and 20 MB more video memory, only
  while it is on.

## 0.86.0 — 2027-01-01

Uninstalling now cleans up after itself. Folders open in your file manager
instead of a terminal, and a display's adaptive sync stays the way you set it.

### New

- **Turn the bar's right-click off.** Studio → Bars → Behaviour → *Right-click on
  empty bar space* has a new choice, **Nothing**. The main menu then opens only
  from its button or your shortcut. Switching off every row of the shortcuts menu
  sets it too, so the setting always says what a right-click does.

### Improved

- **A clean goodbye.** `mandara uninstall` also removes its cache, its admin
  helper, its `PATH` lines and what it set in other apps, which get back the
  colors, icons, fonts and sounds they had before. It asks whether to delete your
  settings and downloads too, and lists everything that stays, with the command
  that removes `greetd` and `cage`.
- **One default for every app.** Picking a default app in Studio → Applications
  now also holds on desktops that keep a list of their own, such as Plasma.
- **Memory figures that count everything.** Studio's Home and Performance pages
  now add up every Mandara process, helpers included, and show the fair share of
  memory (PSS), as the performance guide does.

### Fixed

- **The volume no longer jumps back on Plasma.** Plasma's volume keys stop at
  100 %, and pressing one at 130 % threw the volume down to 100 %. Mandara now
  keeps to Plasma's own ceiling. For more, turn on *Raise maximum volume* at the
  bottom of Plasma's volume popup.
- **Adaptive sync stays on.** Hyprland calls it off whenever it isn't needed at
  that moment, and Mandara saved that as your choice. It now saves only what you
  choose in Studio → Displays, *Fullscreen only* included, and a setting of your
  own in your compositor's config counts again.
- **Folders no longer open in a terminal.** Links to folders go to your file
  manager. A terminal app that says it can open folders is used only when nothing
  else can or when you picked it, and a file manager that runs in a terminal gets
  one. Removing skwir no longer leaves it behind as the default.
- **Switching Wi-Fi networks.** A network saved more than once is joined with the
  entry that works on your Wi-Fi card, by priority and last use, instead of
  whichever came first. If joining fails, Mandara now says why. Studio → Network &
  Bluetooth has a *Connect* button on every saved network. Thanks to @cikurman.
- **Network rows keep Connect on the right edge.** Long network names no longer
  push the Connect control off the row; every row's control lines up on the
  same trailing edge, clear of the panel's scrollbars. Thanks to @tekwiz99.

## 0.85.1 — 2027-01-01

The website and the README now say plainly what Mandara is for.

### Improved

- **The last shell you'll ever need.** The homepage and the README start with six
  reasons to stay: change anything, tuned to the frame, runs where you do,
  respects your config, agents first, tested and reviewed.

## 0.85.0 — 2027-01-01

Your desktop can look bolder now. Lists, tiles, icon badges, notifications and
on-screen displays each have new designs to pick in Studio, and the look maker
knows how to put them together. Nothing changes until you pick one. Uninstalling
Mandara gives you your old login screen back. On Plasma, monitor brightness works
with HDR on, and your bars stay where they are when you peek at the desktop.

### New

- **Lists that read as one block.** Studio → Themes → Components → Lists joins the
  rows of the lists in panels into one rounded block, or gives each row a plate
  of its own.
- **Shapes behind icons.** *Icon badges* puts the icons in panels, rows, tiles and
  notifications on a circle, cookie, flower, sun, arch and more. *Mixed* gives
  every icon a shape and a color it always keeps.
- **Tiles that change shape.** Quick settings tiles can be pills while off and
  square off as they go on.
- **An on-screen display that fills up.** With the *Filled* design the card itself
  is the level, with a large number on it. Its edge is a wave when your progress
  bars are wavy.
- **Notifications with a header strip.** The app and the time sit on a colored
  strip above the text, and urgent ones stand out at once.
- **Ripples.** Buttons, tiles and rows can answer a press with a wave that spreads
  from your pointer.
- **Large titles and numbers your way.** Typography has a weight and a size just
  for them.
- **A bold tonal art style** in the look maker brings all of this together, and
  other styles now and then borrow a piece. The *Tonal* components preset sets
  the same shapes in one click, and *Expressive* is a new motion preset.

### Improved

- **Three levels of contrast.** Contrast is now standard, medium or high. If you
  had high contrast on, it stays on.
- **Three more ways to color from your wallpaper:** Neutral, Content and Rainbow.

### Fixed

- **Uninstalling Mandara brings your old login screen back.** If Mandara Login
  was your login screen, uninstalling left it behind, and removing a package
  could leave no working login screen at all. Now the one you used before (SDDM,
  GDM, LightDM, another greetd greeter or the text login) comes back first. If
  it isn't installed any more, another one you have takes over. The `.deb`,
  `.rpm` and Arch packages do the same when you remove them; restart afterwards
  instead of logging out. Want to keep Mandara Login? Use
  `mandara uninstall --keep-login-screen`.
- **Brightness works with HDR on Plasma.** Many monitors ignore brightness
  commands while HDR is on, so Mandara's slider and keys did nothing there. On
  Plasma, Mandara now asks Plasma to change the brightness of your monitors,
  which works with HDR on or off and keeps both in step. It also works without
  adding yourself to the `i2c` group. Thanks to @kamikaze211 for the report.
- **Plasma's brightness keys show Mandara's pill.** Changing a monitor's
  brightness with Plasma's own keys or settings showed nothing, because Mandara
  turns Plasma's pill off. Mandara now shows its own, and its slider follows.
- **Bars and the dock stay when you peek at the desktop on Plasma.** Plasma hid
  them with your windows, because it didn't know they were panels. Now it does.
  Thanks to @kamikaze211 for the report.

## 0.84.0 — 2027-01-01

The installer now makes sure Mandara can run on your system before it changes
anything.

### Improved

- **The installer checks for a compositor first.** Mandara needs a Wayland
  compositor it supports. If you have none, the installer now tells you before
  touching your system and offers to install one from your distribution. If
  you'd rather do that yourself, it stops with nothing changed and shows the
  command to run. It also notices a compositor that can't work, such as River
  0.4 or KWin without Plasma's login session. To install Mandara first and add a
  compositor later, use `--without-compositor`.
- **It tells you where to go next.** Installing from GNOME, Cinnamon or another
  desktop Mandara can't run on? The last line now says which session to choose on
  your login screen, instead of a command that wouldn't work there.

## 0.83.0 — 2026-12-31

Community plugins can now control anything the shell can do with a command, and
you decide, one part of the shell at a time, which of them may.

### New

- **Community plugins can control the whole shell.** Anything Mandara can do with
  a command is now open to plugin makers: volume, displays, Wi-Fi, Bluetooth,
  bars, looks, windows, apps, power, notes and more. You stay in charge: each
  part of the shell is its own permission in Studio, off until you switch it on.
  Before a plugin turns off the computer, installs or removes software, runs a
  program, opens files or goes to a web address it picked, Mandara shows you the
  exact command and asks, every time. Passwords, permissions, other plugins and
  Mandara's settings file stay out of reach.
- **Plugin makers can see what each command needs.** `mandara commands --json`
  names the permission and how careful Mandara is with it, and live states such
  as the volume or the open windows arrive as they change. The new Quick
  controls example, a volume slider with switches for a bar or a side bar, shows
  how it all fits together. The website has a section on building plugins, and
  one file for AI agents, [mandara.sh/llms-full.txt](https://mandara.sh/llms-full.txt),
  holds every guide, the plugin interface and that example.

## 0.82.0 — 2026-12-31

The lock screen can open with your fingerprint, and community plugins can be
real controls on any bar: sliders, scrolling and switches, for the night light
too, with your permission. Your displays come back the way you set them up on
labwc and other compositors that don't remember them, panels stay tidy in the
looks you generate, and the shelf shared with file managers copes with drives
that don't answer.

### New

- **Community plugins can put controls on any bar.** A plugin's bar item can now
  hold a slider, upright on a side bar, and change a value as you scroll over
  it. It knows which way its bar runs and how much room it has, so one plugin
  fits the top bar, a side bar and the sidebar.
- **Plugins can switch the night light and set its warmth**, if you grant them
  the night light setting, so a bar item for it is possible. Your place and the
  apps that pause it stay private.
- **Unlock with your fingerprint.** The lock screen can show a fingerprint first:
  its glass lines fill with your accent colours, like liquid, when it knows your
  finger, and with red when it doesn't. A button under it switches to the
  password and back, and a typed password no longer waits for the reader. NixOS
  sets it up when fprintd is on; elsewhere it takes one small PAM file,
  described in the lock screen guide. Thanks to @joskiiiiki.

### Improved

- **Long lists in community plugins show a scrollbar**, in their panels and
  sidebar cards.
- **The Network panel on a low screen** shortens the list of networks first, down
  to three rows, before everything scrolls. Rows use their whole width again, and
  make room for a scrollbar only while there is one.
- **One file that can't be reached no longer holds back the others.** When a
  file manager puts files on your shelf or renames them, each file is answered
  for by itself: one on a network share whose server is gone waits, the rest
  are on the shelf at once.

### Fixed

- **Your display settings return with the monitor** on labwc, River, dwl and the
  other compositors that keep none themselves: after waking from suspend, or when
  you plug a monitor in again, it gets the mode, place and scale you saved in
  Studio, and one you switched off goes off again. Unplug the only one that's on
  and another comes on.
- **The Volume panel no longer goes blank at 100%** on a slim side bar. "100%"
  was a little too wide for the bar, which hid the item and emptied the panel
  hanging from it. Figures on a side bar now fit it, and an open panel stays as
  it is whatever happens to its item.
- **The main menu's switches line up with the cards beside them** in every theme
  and look. Larger corners, outlines and some fonts made the cards taller than
  the switches.
- **The clipboard's search field** and the radio's station fields draw one frame
  in every text field design, with the icon and the text inside it.
- **The System panel fits its cards** with every font: the processor's speed and
  temperature sit beside the load instead of running into the edge, narrow graphs
  end inside their box, and *All processes* lines up with the rest.
- **The battery level shows on side bars**, under the battery instead of beside
  it.
- **Saved displays are put back at login even while the monitors are still
  starting up.** Mandara tried once and gave up if they changed meanwhile.
- **The lock screen shows your profile picture** when it's a `~/.face` file, as
  the menu already did. Thanks to @ZeLzzzz.

### Under the hood

- [The shelf on the bus](docs/plugins.md#the-shelf-on-the-bus) is called
  `sh.mandara.Shelf1` now, `Add` and `Moved` answer for each file, and `List`
  says when there are more files than it lists and leaves room for details to
  come. No released file manager used the old name.

## 0.81.1 — 2026-12-31

The changes in this release, taken from its commit history.

### Changes

- Keep row controls clear of both scrollbar lanes.
- Separate nested scrollbar lanes and drop the fixed panel cap.
- Use is_multiple_of in veil test for clippy.
- Virtualize nearby network rows with uniform_list.
- Scroll all nearby networks under a fixed panel header.

## 0.81.0 — 2026-12-31

The dock's glass can blur what's behind it, like the bar's, and the launcher's
grid can open on your pinned apps, which you can now drag into order. Logging
out brings SDDM's login screen back. Every nearby Wi-Fi network stays reachable
in the Network panel.

### New

- **Blur behind the dock.** Studio → Dock has a switch for it next to the glass
  opacity, off until you turn it on, so a see-through dock can match a
  see-through bar. Your compositor draws the blur; where it can't, Studio says
  so.
- **The launcher's grid can open on your pinned apps.** Pick it with *First
  page* in Studio → Launcher → Results. Typing still searches every app. To
  pin an app, right-click it and choose *Pin in Launcher*.
- **Drag pinned apps into your own order.** While nothing is typed, drop one on
  another in the launcher's grid or list and it takes that place.

### Fixed

- **Long text in a field follows what you type.** Studio's fields, and every
  other one-line field, cut off a long list at the edge, so you typed out of
  sight. The text now moves with the cursor.
- **Logging out of KDE Plasma no longer ends on a black screen.** Mandara's *Log
  out* now does what Plasma's own does: apps can ask about unsaved work, and
  SDDM's login screen comes back.
- **SDDM's login screen comes back after logging out of the other compositors
  too**, such as labwc or River, and COSMIC logs out as its own menu does.
- **The Network panel reaches every nearby Wi-Fi network.** The header and
  connection card stay fixed while the list shows as many rows as `Networks
  shown` sets and scrolls to the last network, however many access points are
  around, instead of stopping early or clipping rows past the panel edge. Only
  the rows in view are built, so a crowded place stays light.

## 0.80.0 — 2026-12-31

The desktop's shelves and the shelf in Skwir, Mandara's Files app, are one.

### New

- **One shelf for the desktop and Files.** With Stash on, its floating shelves
  and Skwir's shelf hold the same files: drop a file on either and it's on both,
  take it off either and it's gone from both, and a file you rename in Files
  stays on the shelf. It works from Skwir's next version on; *Open in Files* in
  a shelf's menu shows it there. Other file managers can join in:
  [The shelf on the bus](docs/plugins.md#the-shelf-on-the-bus).

### Improved

- **Show in folder on a shelf selects the file** instead of only opening its
  folder.

### Fixed

- **A file with an unusual name no longer keeps Stash from saving.** One shelved
  file whose name isn't valid text could lose every shelf at the next start.
- **A shelf's shadow fades out** on light windows instead of ending in a faint
  square.
- **Menus on a low shelf scroll,** so their last entries can be reached.

## 0.79.0 — 2026-12-31

Mandara and Skwir, its Files app, keep one list of the apps you install.

### Improved

- **Apps installed from Skwir are Mandara's too.** Mandara and Skwir now share
  the list of apps installed from files, so whichever one you install an app
  with, the other shows it and removes exactly its files. Apps Skwir installed
  before you had Mandara are listed as well, with a Skwir badge.

### Fixed

- **A damaged list of installed apps is never replaced.** When Mandara can't
  read the list, it now says so and leaves the file alone. Nothing in it is
  lost, and nothing is installed that Mandara couldn't remove again later.
- **A portable app's file names can't change its launcher entry.** A line break
  hidden in a name inside the archive is no longer copied into the entry.

## 0.78.2 — 2026-12-31

Every built-in plugin was gone through, line by line, to do less work: the bar,
its panels, the sidebar and the desktop now draw only what changed. Video
wallpapers and screen recordings use what your processor is best at, and updates
bring the build that fits it.

### Improved

- **The bar and its panels are lighter on your processor.** Going through the
  bar, every default panel, the sidebar and the launcher now takes 29% less
  processor time for drawing and 36% fewer memory requests, and the bar by
  itself 11% and 29% less. The sidebar needs 68% less while it's open and the
  weather panel 60%: a moving sky no longer draws the cards around it again. The
  busy network and resources panels need 28% and 39% less. Memory stays as it
  was. Measured with release builds of before and after, side by side on one
  computer.
- **Video is about five times lighter on the processor.** Playing AV1 without the
  graphics card's help, and encoding screen recordings and generated video
  wallpapers, now runs on code made for AVX2, AVX-512 or ARM's NEON. Mandara
  checks what your processor has while it runs, so every download gets it. For the
  same 1080p clip on a Ryzen 9 9950X, decoding took 58 ms instead of 319 ms and
  encoding 2.1 s instead of 10.7 s.
- **You get the build for your processor.** Updates now move a plain x86-64 install
  to the build for AVX2 processors when yours is one, as `mandara install` already
  does; that single update downloads the full package. There, shrinking a 4K
  picture takes about half the time. On Arch, `mandara-shell-bin` follows the
  `-march` in your `makepkg.conf`.
- **Plugins rest when you can't see them.** Panels you closed or replaced stop
  their timers and lookups at once, and pictures they loaded are let go.
- **Downloads leave the dock alone.** A file on its way no longer makes the dock
  read its folders again and again.

### Fixed

- **Playing with a controller keeps the screens on.** Compositors don't count
  controllers as input, so screens could dim, lock or go dark in the middle of a
  game. A button or stick now counts like the mouse does, and a worn stick that
  drifts doesn't keep the screens on all night. Thanks to @mqrkin for the report.
- **Mini stats shows the temperature** on Linux.
- **The Share chip pulses** while your screen is shared, as it was meant to.
- **The presentation timer counts from its first second** instead of standing
  still for a minute.
- **Copying a link in Feeds says so.**
- **Studio → Maintenance no longer warns about app themes that are already
  exported.** *App theme files* now looks where each app's theme really goes,
  stays quiet when no app follows Mandara's colours, and notices when a single
  file is missing. Thanks to @BerniceHole.

### Under the hood

- Every file that registers a plugin starts with the rules this review came
  down to, and a test checks that they stay. They are explained in
  [Rules for plugin code](docs/performance.md#rules-for-plugin-code).

## 0.78.1 — 2026-12-31

A quick fix for everyone who uses Mandara's fonts in their other apps.

### Fixed

- **Firefox opens again with Mandara's fonts.** With *Fontconfig* or *Web
  browsers* switched on under Studio → Typography → System fonts, Firefox could
  crash before its window appeared. Mandara now writes a much smaller font rule,
  which also makes each font lookup quicker, and it replaces the old one by
  itself the next time the shell starts. Then open Firefox again.

## 0.78.0 — 2026-12-30

Studio's Bars page gets a bar builder, and the System pages, Applications,
Plugins and Compositor are tidied into tabs. Mandara runs on Zoolander, the
sixteenth compositor it supports natively, window rules can decide how a window
opens, the dock can preview an app's windows, you can draw on a screenshot before
you take it, the calendar takes events of your own, four lifelike pets can sit on
your desktop, and the visualizer follows your sound to another output.

### New

- **Add your own events to the calendar.** Open the clock, pick a day and press
  **+** (or `N`): give the event a title, make it last all day or set its times,
  and let it repeat if you like. Press one of your events to change or delete it.
  They show up and get their dot like any other calendar's, those with a time
  remind you before they start, and they stay in a file on your computer. `mandara msg calendar event add "Dentist" 2027-01-05
  09:30` does it from a terminal. Thanks to @amirhossein-fzl for the idea.
- **Mandara runs on Zoolander.** PikaOS's compositor gets its own driver: each
  monitor's workspaces on its bar, the layout pill (a click takes the next one),
  windows you can move between workspaces, and a shortcut sheet read from the
  running config. Your config stays yours; `mandara setup --compositor zoolander`
  shows the one line that starts Mandara. It follows Zoolander's published
  protocol and hasn't met a running Zoolander yet, so tell us how it does on
  yours.
- **Window rules say how a window opens.** Open an app in fullscreen, maximized
  or without taking the focus: three new options under Studio → Compositor →
  Window rules, for Niri, MangoWM and Hyprland. Thanks to @TheDifferentOne.
- **Window previews on the dock.** Hovering over a running app in the dock can
  show live thumbnails of its open windows above the maximum zoom height, with a
  click to switch and a close button on each card. Turn it on in Studio → Dock →
  Behaviour → *Window previews*, and adjust the card width and how many sit side
  by side. Thanks to @Mesyme.
- **Pick what a middle click does in the dock.** Open another window of the app,
  as before, or close the one in front: Studio → Dock → Behaviour → *Middle
  click*. Thanks to @kamikaze211 for the idea.
- **Right-click an app in the launcher.** A small menu opens with the app's own
  actions, such as a private window or its profile manager, next to Open, New
  Window, Keep in Dock and Pin in Launcher. The Menu key or Shift+F10 opens it
  for the selected app, in every launcher look. Thanks to @amirhossein-fzl for
  the idea.
- **Real-looking desktop pets.** The old drawing makes way for a cat, a dog, a
  rabbit and a fox with fur, whiskers and bright eyes. They breathe, blink, look
  around, swing their tail, sway to your music, sleep after midnight and enjoy a
  click. Pick a coat and a name, and set their size from 40 to 400 px with the
  slider in Studio → Desktop → Widgets; a new pet starts small.
- **Draw on a screenshot before you take it.** The capture toolbar has a pen, a
  highlighter, arrows, boxes, circles and numbered steps, in eight colours and
  three thicknesses, with undo and redo. Blur or pixelate what is private: it is
  hidden in the saved picture itself, and in the text you copy from it. Thanks
  to @amirhossein-fzl for the idea.
- **A bar builder in Studio.** Studio → Bars → Items is now one place for your
  bars: add one, pick it, and see it drawn on your screen with its items. Drag
  items on the drawing or in the lists below it, move the bar to another edge
  with a click, rename, copy or switch it off, and jump straight to its presets,
  layout, look and behaviour.

### Improved

- **Bars → Behaviour and Sidebars are tidied up.** Behaviour keeps what the mouse
  does together, and the shortcuts menu is one list of rows you can move, switch
  off or add to. Sidebars asks what each edge holds, then shows one thing at a
  time. The two kinds have names you can tell apart: the *Widget sidebar* slides
  out with tabs and widgets, the *Regular sidebar* is a slim bar of items.
- **The Compositor page has tabs.** Overview, Look, Window rules (with a count),
  Layouts and the generated file each get their own, and you only see the ones
  your compositor can use. A window rule's options are one even list.
- **The session menu's preview shows where it opens.** Standing menus sit at the
  edge of the card or panel they come from, and rows run across the top.
- **The System pages in Studio are easy to look through.** Displays, Audio &
  Media, Network & Bluetooth, Power & Idle, Input and Date, Time & Location are
  split into tabs with a few short groups each, like the Desktop pages. Every tab
  has its own link, such as `mandara studio displays/night-light`.
- **Applications and Plugins use the same tabs, with counters.** A small number
  beside a tab says how much it holds: installed apps, plugins, rules, hooks. It
  turns amber when something waits for you, such as plugin updates.
- **A calmer Studio.** Home and every other page lose the coloured squares around
  their icons: icons stand plainly beside their text, cards are one clean surface
  with thin lines between their rows, and figures stand in line. Quick settings
  are simple rows with a switch, and every page of Studio is listed on Home, one
  click away.
- **Studio is lighter to use.** Only the tab you look at is built. Scrolling
  Displays or Audio & Media now takes about 40% less processor work per frame,
  Network & Bluetooth 30% and Power & Idle 20%, with far fewer short-lived memory
  allocations (45% fewer on Displays, about 70% fewer on Audio & Media and
  Network). While one of those pages is open, Studio holds 5 to 7% less memory.

### Fixed

- **Repeating events carry on past a clock change at midnight.** Where the clocks
  jump at midnight, as in Cairo, a repeating event could stop on that day.
- **Space and Enter press a control once.** On some panels one key press counted
  twice, so a switch turned on and straight off again.
- **A hidden dock stays out while your pointer rests on the screen edge.** It
  used to open and close over and over there, most of all on Niri. Thanks to
  @TheDifferentOne.
- **Videos without a title show up in Media.** Celluloid and other players send
  only the file's address when a video has no title of its own; Mandara now shows
  the file's name, with the usual controls. Thanks to @TheDifferentOne.
- **An app's name shows again when you come back to it in the dock.** Leaving
  the dock from an icon and returning to the same one showed no name.
- **The launcher's list stays where you scrolled it.** Moving the mouse to an app
  after scrolling only highlights it; the list no longer jumps back. Thanks to
  @oh-wind.
- **The visualizer keeps up when you switch outputs.** Move what plays to a
  headset or another speaker and the bars follow it, with no more repeated
  “Permission denied” lines in PipeWire's log. Thanks to @Asanilo.

## 0.77.0 — 2026-12-30

Studio's desktop pages are tidied into tabs, so every setting is a glance away.
Lists inside a page scroll on their own, the Main Menu's corners match the bar,
and Maintenance reports only what matters to you.

### Improved

- **The Desktop pages in Studio are easy to look through.** Dock, Launcher,
  Window Switcher, Notifications and On-Screen Displays are split into tabs like
  Themes, each with a few short groups that are already open. Search results say
  which tab a setting is on, and every tab has its own link, such as
  `mandara studio dock/appearance`.
- **Bars has a tab for each job.** Items, Presets, Layout, Appearance and
  Behaviour each hold one part of a bar, and one line switches between your bars.
- **The dock's preview sits with the settings it shows.** Change the size,
  magnification or material and see it right above.
- **The launcher's search sources fit in one short list.** Each has its prefix, its
  switch and whether plain searches include it on a single row.

### Fixed

- **Every tab is in reach in a narrow Studio window.** Tabs that don't fit scroll
  with the wheel or a drag, small arrows show where there are more, and the tab
  you open is always in view, in Arabic, Persian and Urdu too.
- **Short text fields keep to their place.** Keyboard labels and colour stops in
  Studio no longer reach over what is next to them.
- **Scrolling a list no longer moves the page behind it.** In Studio and
  everywhere else, a list inside a page scrolls alone until it reaches its end,
  and only then the page goes on. Thanks to @Asanilo.
- **Bright windows no longer show through the Main Menu's corners.** The two
  curved corners now take the bar's colour, and the tab that slides out under
  the pointer stays solid. Thanks to @Nasrullaunais.
- **An old copy no longer hides your update.** If your desktop starts a Mandara
  in `/usr/local/bin`, Studio and the installer now show the one command that
  makes it use the new version. Thanks to @cikurman.
- **Commented-out Hyprland shortcuts are left alone.** Maintenance no longer
  counts shortcuts and startup programs inside a Lua `--[[ … ]]` comment as
  conflicts. Thanks to @haooodev.
- **Maintenance follows your text recognition setting.** It counts and repairs
  only the models for the script you chose under Screenshot, and none while the
  Screenshot plugin is off. Thanks to @BerniceHole.

## 0.76.0 — 2026-12-30

Mandara makes you whole desktops in 24 art styles, without end. The dock can sit
right between the pills of a bottom bar, and glass pills can stack their items on
two rows.

### New

- **Looks in 24 art styles.** The look generator now draws a whole desktop as one
  picture: liquid glass, art deco, comic book, zen, blueprint, mashrabiya,
  synthwave, cut paper and many more. Each brings clocks, dates and ornaments that
  belong together, and dresses the dock, panels, notifications, lock screen and
  everything else to match. Pick a style or be surprised in Studio → Themes →
  Looks.
- **Sixteen ornaments for your desktop.** Sunbursts, orbits, woven stars, arches,
  a brush stroke, hills, a skyline and more, in your theme's colors: Studio →
  Desktop → Widgets → *Decoration*. *Another variation* draws it anew.
- **How many community plugins there are.** The Community tab in Studio → Plugins
  shows their number on GitHub, read again every hour while the page is open.
- **The dock between the bar's pills.** With glass pills at the bottom and
  nothing in their middle, the dock can sit right between them: Studio → Dock →
  *Share the edge with the bar*. Its icons shrink to fit, and where there isn't
  enough room it goes back above the bar. Thanks to @Mesyme.
- **Glass pills with two rows.** Studio → Bars → *Pill rows* stacks a pill's
  items on two rows, always or only when they no longer fit, so a full bar keeps
  everything in sight on a narrow display. Works on second bars too. Thanks to
  @Mesyme.

### Improved

- **The look generator shows the real thing.** The preview and the ideas beside it
  draw every widget as your desktop would.

### Fixed

- **A generated look starts from a clear desktop.** Widgets of the theme before it
  no longer lie across it. Yours are set aside, and come back with *Put back* or
  one of the ready-made looks, up to the 24 widgets a desktop holds.
- **Clock dials are easier to read.** On an analog clock with the day in its dial,
  the day takes the place of a number and no longer covers it, and on dials that
  aren't round the hour marks stay inside.
- **The dock always stands above a bar on its edge.** Moving the bar to the
  dock's edge, or switching the dock off and on, could leave it on top of the
  bar's items. Its menus open right at their icons there too.
- **A crowded bar in Arabic starts at workspace 1.** On a narrow display an item
  without enough room now loses its far end in right-to-left languages, as it
  does in English.
- **A security update for the system bus library.** Mandara uses the latest `zvariant`.

## 0.75.0 — 2026-12-29

Unlock with a fingerprint, your face or a security key, see birthdays in your
calendar, pick a keyboard layout from a list, and scroll over the bar to change
workspaces or windows. Plasma gets one volume pill and shortcuts that work.

### New

- **Unlock with a fingerprint, face, or security key.** Press Enter on an empty
  lock screen or wake your computer to unlock without typing a password — and
  start typing at any time to use your password instead. Off by default; turn it
  on and see what sign-in methods your system has ready in Studio → Login & Lock
  Screens → Lock. Thanks to @Nasrullaunais.
- **The pointer in your screenshots, or not.** The snipping toolbar has a button
  for it (or press P): the picture changes right away, so you can decide after
  the screen is frozen. Your choice stays for the next one. Thanks to
  @pirate-boop.
- **Birthdays in your calendar.** Add a contacts file (.vcf) and everyone's
  birthday shows up each year in the clock panel. Google Contacts writes one
  with Export → vCard, so Mandara needs no access to your account. Thanks to
  @TheDifferentOne.
- **Scroll through workspaces and windows on the bar.** The wheel over the
  workspace pills switches workspaces, over the active window's title it goes
  through the windows. Thanks to @fmitesh007.

### Improved

- **Pick your keyboard layout from a list.** Right-click the layout in the bar;
  a click still goes to the next one. Thanks to @pirate-boop.
- **The brightness slider belongs to its display.** With several displays, the
  slider in the sidebar and main menu changes the monitor you opened it on.
  Thanks to @TheDifferentOne.
- **One volume pill on Plasma.** Turn on *Hide Plasma's own pills* in Studio →
  On-Screen Displays and only Mandara's show for volume and brightness. Plasma's
  come back when you turn it off or uninstall Mandara.
- **Shortcuts on Plasma are easy to set.** Add *Mandara Studio* in System
  Settings → Shortcuts and give a key to the launcher, the power menu,
  screenshots or the lock, wherever Mandara is installed.
- **The Music app keeps to itself.** The Playhead that Mandara installs shares
  no anonymous usage data unless you turn it on in its settings. Thanks to
  @edinabazi, who added this for Mandara.

### Fixed

- **Going back to your old login screen takes one command.** The undo line
  Mandara shows, also when you uninstall it, now switches the login service
  back too: `sudo mandara greeter restore latest --apply`.
- **Long lines in Studio's status cards stay inside them,** in Arabic, Persian
  and Urdu too.
- **A pinned panel stays open for a screenshot,** so you can take it together
  with the desktop. Thanks to @pirate-boop.
- **The login screen says what it waits for.** If your computer asks for a
  fingerprint, "Place your finger on the reader" shows up right then, not
  after. Updating asks for your password once to renew the login screen.
  Thanks to @TheDifferentOne.
- **Apps come to the front when you click their tray icon or notification,** if
  they support it. Thanks to @kadheerk49.
- **The recorder's "Focused display" is the one you're on,** also with the panel
  open or no window there. Pop-up notifications follow the same rule. Thanks to
  @TheDifferentOne.
- **Sound works with every HDMI output,** those that offer Dolby TrueHD or
  DTS-HD included. Thanks to @therealdealsuae-a11y.

## 0.74.0 — 2026-12-29

The bar turns around in Arabic and other right-to-left languages, Studio shows
everyone who built Mandara, a bar item hides without losing its place,
networks and Bluetooth devices show as their panels open, and Mandara settles
on less memory.

### New

- **Hide a bar item for now.** In Studio → Bars, every item in the layout
  designer has an eye button: press it and the item leaves the bar but keeps
  its place, press it again and it is back where it was. Works on the side bars
  too. Thanks to @pirate-boop.
- **A bar that reads right to left.** In Arabic, Persian and Urdu the whole bar
  is mirrored: the launcher and workspace 1 start on the right, the status items
  end on the left, and every item, custom ones and plugins included, follows.
  Studio's bar designer shows it the same way.
- **Meet the people behind Mandara.** Studio → About shows them as a grid of
  round pictures. Rest the pointer on one and it grows into a card with their
  name and contributions; click it to open their profile. Search finds anyone,
  and the arrow keys work too.

### Improved

- **The sidebar opens on hover only where you want it.** Studio → Displays →
  Shell on each display has a row for it: leave out the laptop's own screen,
  for example, and its edge stays quiet. Your shortcut and the bar's button
  open the sidebar everywhere. Thanks to @522247020 for the idea.
- **The lock screen can ask for more than a password.** Live messages from PAM
  modules now appear while checking, and multi-step prompts — such as one-time
  codes or a password after a biometric check — hand control straight to the
  field. Password-only setups keep their existing behaviour. Thanks to
  @Nasrullaunais.
- **Lighter in memory.** Mandara takes about a fifth less memory at rest and
  over a quarter less after you have opened many panels, and is just as fast.
- **Nearby networks and devices, without asking.** Opening the Network panel
  looks for Wi-Fi networks right away. Opening the Bluetooth panel searches for
  devices when none is connected, and a search you start there ends when the
  panel closes. Thanks to @tachy001 for the idea.
- **The machine card names your real screen.** The desktop widget shows the
  display's own resolution, refresh rate and scale, such as 2256×1504 @ 60 Hz
  (1.5×), and Studio lets you pick which lines it shows. Thanks to @tachy001.
- **Crisper Arabic on the bar.** Arabic text now rests on exactly the same line
  as the Latin text and numbers beside it, and Arabic dates spell the day and
  month in full (الثلاثاء 29 ديسمبر).

### Fixed

- **The Arch packages build from source again,** with their own tests on.
  Thanks to @THMonster for the report.
- **Log out on newer Hyprland.** With a Lua config, the only kind Hyprland 0.57
  reads, Mandara now asks it to exit the way it expects. Older versions log out
  as before. Thanks to @haooodev for the fix.
- **Snip on a rotated monitor.** With a screen turned on its side, upside down
  or mirrored, the snipping tool now shows it upright and takes exactly the
  part you select. The color picker, panel pictures and screen recordings
  follow it too. Thanks to @arcesannemannmartin for the report.
- **Turn a monitor and the bar turns with it.** Rotate a screen while Mandara
  is running and its bar takes the new width and edge right away.
- **Every snipping button on narrow screens.** Where the toolbar doesn't fit in
  one row, it now takes two.
- **No tinted bar at the edge of translucent lists.** Lists in panels, the
  sidebar tab strip and Studio now fade out into the glass behind them instead
  of painting a solid strip on top, and each edge fades only while there is
  more to scroll. Thanks to @Nasrullaunais.
- **The Dock's menus open beside the Dock** on every edge of the screen, also
  where the Dock or the bar keeps windows away. Thanks to @JiangZichuanl for the
  report.
- **Fewer false alarms from `mandara setup --check`.** A key that uses a launcher
  only to pick from another tool's list is left alone, and an old `auto`
  location no longer warns on every command. Thanks to @tachy001 for the report.
- **Click a search field where you like.** On Studio's About and GPUI Universe
  pages the whole field now takes the click, not only its text.

## 0.73.0 — 2026-12-29

Make as many new Looks as you like, see your windows from the taskbar, and
start typing in any panel you open with a shortcut.

### New

- **A new Look whenever you want one.** Studio → Themes → Looks makes them for
  you, without end: answer a few friendly questions, or set the colors, bar,
  clock, motion and more yourself, and leave the rest to surprise you. Try one
  on, put your desktop back with one click, and press *Save* only for the ones
  you want to keep. Nothing is saved before that.
- **Every new Look brings its own bar.** The launcher, workspaces, clock, sound,
  notifications and power button are always on it; everything else turns up by
  chance, the most useful items most often. Studio's Style tab sets how many
  there are or draws them again, and items you placed yourself stay.
- **Save your desktop as a Look at any time,** with or without a Look on. It gets
  a two-word name that suits its colors, ready to type over, and you can rename
  a saved Look whenever you like.
- **Looks have a tab of their own** in Studio → Themes, right after Colors &
  style.
- **Window previews in the taskbar.** Rest the pointer on an app, or
  right-click it, to see its windows: click one to switch to it, or close it
  right there. Apps with many windows get a list that scrolls. Pin the panel
  or pop it out to keep it. Turn it on in Studio → Plugins → Taskbar →
  Window previews. Thanks to @pirate-boop for the idea.
- **Name your display profiles.** Studio → Displays lets you type a name as you
  save a profile, or change it later with the pencil. Keep several for the same
  monitors: the one you used last comes back on its own. The round arrow on a
  profile saves the current arrangement in it. Thanks to @TheDifferentOne for
  the idea.
- **A wallpaper that stays put on Niri.** Turn on *Keep the wallpaper still*
  in Studio → Wallpaper and one wallpaper stays in place behind your
  workspaces, in the Overview too, while windows and widgets move. Transitions
  and video wallpapers play as before. Thanks to @Asanilo for the idea.
- **A border for the dock.** Studio → Dock → Appearance draws a line around it,
  as wide and as see-through as you like, in your theme's accent, a neutral
  tone or a color of your own. Thanks to @TheDifferentOne for the idea.
- **Plugins can build a taskbar of their own:** app icons, hover and right
  clicks on any part of a bar item, a panel that opens right at that part,
  and, with your permission, live window pictures they show but never get.
  PLUGINS.md has the details.

### Improved

- **The plugin store asks GitHub once.** Every community plugin now arrives
  in a single request, kept for six hours, and searching it is instant.

### Fixed

- **Panels are ready for typing.** Open clipboard history or any other panel
  with a shortcut and start searching or use the arrow keys without clicking
  first, also on Niri and popped out of the bar. What you type first in the
  clipboard starts a new search. Thanks to @Asanilo.
- **Brightness follows the screen you use.** With the laptop's own screen off,
  the sidebar's slider and the brightness keys now change the monitor that is
  on, starting from its real level. Thanks to @TheDifferentOne for the report.
- **World clocks sit straight on the bar.** A city's short name and its time now
  share one line. Thanks to @TheDifferentOne for the report.
- **One press of Enter is one press.** Buttons, switches and cards in plugins
  no longer react twice when you use the keyboard.
- **Your motion comes back too.** Leaving one of your own Looks also gives back
  the motion, launcher look and hot corners you had before it.
- **Your login apps start your way.** When you keep your own copy of an app's
  startup file in `~/.config/autostart`, Mandara now uses all of it, with your
  command and options, in place of the system's. Thanks to @haooodev for the
  report.

## 0.72.2 — 2026-12-29

Switch app templates on without waiting for all the others, and on NixOS,
download released versions of Mandara instead of compiling them.

### Improved

- **App templates apply much faster.** Switching one on now sets up that one
  alone: the others keep their files, and their setup commands run again only
  when there is a reason to, such as a new theme, a changed file, an earlier
  step that ran or a fresh start of Mandara. Colors that stay the same
  no longer make your compositor reload, and Studio lets the running shell do
  the work instead of doing it a second time. To set everything up again,
  press *Apply* in Studio → Templates. Thanks to @Nasrullaunais.

### Fixed

- **NixOS downloads Mandara again.** Every released version is now prebuilt in the binary cache, and changes to the website or the guides no longer make your system compile it from source. For small laptops there's a new `nix-cached` branch that only ever offers a version that's ready to download; the install guide has the few lines to copy.
- **A tidy website on phones.** The release badge keeps its dot round and uses
  a shorter description to fit on one line on narrow screens. Thanks to
  @wey-gu.

## 0.72.1 — 2026-12-29

The changes in this release, taken from its commit history.

### Changes

- Focus clipboard history when opened by a shortcut.

## 0.72.0 — 2026-12-28

Keep your own Looks in order, with every change saved in place, and see
Mandara Login where it belongs on NixOS.

### Improved

- **Your Look stays your Look.** Change anything while one of your own Looks is
  on and the change is saved in that Look, right where it is. Changing a Look
  that comes with Mandara still makes a copy of your own, once.
- **Clear names again.** This update gives plain names to the copies that
  piled up as "Custom · Custom · Custom": "Mine · Custom · Custom" becomes
  "Mine 2". Copies that are exactly the same become one, the Look you use
  stays on, and the files as they were are kept in
  `~/.config/mandara/looks/before-cleanup`.
- **Yours, apart from the rest.** Studio → Themes shows your own Looks and
  themes in a group of their own, before the ones that come with Mandara. Fold
  the group away, or hide single ones with the eye button and bring them back
  with *Show hidden*. Hidden themes leave the launcher and the main menu at
  once.

### Fixed

- **Clipboard history is ready for typing.** On Niri, open it with a shortcut
  and start searching or use the arrow keys without clicking first.
- **A Look with only a new color stays in your list.** Looks you saved after
  changing nothing but their color are back among yours.
- **Studio knows Mandara Login on NixOS.** The Login manager tab shows it as
  active when the NixOS module set it up. Your system's own configuration
  chooses the login screen there, so Studio says so in place of buttons that
  can't work. Thanks to @pirate-boop for the report.

## 0.71.0 — 2026-12-28

Add con, a fast terminal that wears your colors, and open terminal apps in more
terminals.

### New

- **A terminal you can add: con.** Mandara can now install
  [con](https://github.com/nowledge-co/con-terminal), a fast terminal built with
  the same toolkit as Mandara, and keep it up to date. You find it in Studio →
  Applications → Mandara apps, with one button to make it your terminal.
  Nothing changes unless you add it. For 64-bit Intel, AMD and Arm PCs; thanks
  to con's makers for working on this with us.
- **con wears your colors.** Switch it on in Studio → Templates → Mandara apps,
  choose *mandara* once in con's settings, and its open windows follow every
  theme change.

### Fixed

- **Terminals with options start apps again.** An app that needs a terminal now
  also opens when your terminal's own entry or `$TERMINAL` starts it with
  options, or with a name that has spaces in it.
- **Apps in folders with a `$` in their name** now open from the launcher.
- **No lost clicks on Aqueous.** Switching workspaces now also works at the
  very moment Aqueous closes an idle connection.
- **No more "window not found" in the log** when a panel closes. It was
  harmless: the panel had already gone.
- **Install and Update always fetch the newest version** of skwir, Playhead and
  con, even when one came out after the last check.

## 0.70.0 — 2026-12-28

Choose your own fonts for Korean, Japanese, Chinese and other scripts.

### New

- **Fallback fonts of your choice.** List the fonts you want for scripts your
  interface font doesn't cover, such as Korean, Japanese or Chinese, in Studio →
  Typography → Families. Leave the list empty and Mandara keeps choosing for
  you. Thanks to @BerniceHole.

## 0.69.0 — 2026-12-28

Mandara needs far less memory when idle, and Playhead and con show their own icons.

### Improved

- **Much less memory when idle.** A few seconds after it starts, Mandara now
  settles at about half the memory it used to hold, and goes back there after
  you have used a lot of it. Panels open as fast as before.
- **The Music app shows its own icon.** [Playhead](https://github.com/edinabazi/playhead)
  now has its icon everywhere Mandara mentions it, also before you install it,
  and in the dock, the launcher and the panels.
- **So does the terminal con.** Install [con](https://github.com/nowledge-co/con-terminal)
  and its own icon shows across Mandara, even when it came without one.

## 0.68.0 — 2026-12-28

Type Korean, Chinese, Japanese and more with your input method, install through
Nix again, and open the launcher on the screen you click. GTK 4 apps follow a
light/dark switch with the right colors, Studio shows contributors' new
pictures, and links to the website look their best wherever you share them.

### New

- **Your input method works in Mandara.** With fcitx5 or IBus, you can write
  Korean, Chinese, Japanese, Vietnamese and other languages in the launcher,
  Studio, clipboard search, notes and other text fields. What you are composing
  is underlined, and the suggestions open at the cursor. Thanks to
  @BerniceHole.

### Improved

- **Keyboard shortcuts on KDE Plasma, step by step.** The install guide now
  shows how to open Mandara's launcher with a key there.
- **Guides are easier to find and share.** Every page of
  [mandara.sh](https://mandara.sh/) now has its own title, description and
  picture in search results and chats. Search engines get a map of the site, and
  AI assistants can read
  [all guides in one file](https://mandara.sh/llms-full.txt).

### Fixed

- **The text cursor stays where you type.** After a space at the end of a
  text field, the cursor jumped back to the start until the next letter. In
  Arabic it also stood on the wrong side of a space.
- **NixOS and Nix can install Mandara again.** 0.67.0 needed a newer Rust than
  our Nix package came with, so it failed to build there. The package now has
  the latest Rust, 1.101. Building 0.67.0 from source with Rust 1.97 to 1.99
  failed the same way and works again too. Ready-made downloads were not
  affected.
- **Light/dark switches reach GTK 4 apps with the right colors.** Mandara told
  apps about the switch before it had written their new colors, so some, like
  Transmission, kept the old ones until restarted. The colors now come first.
  Thanks to @mqrkin.
- **The launcher opens on the screen you click.** With two or more screens, on
  desktops like KDE Plasma, clicking the launcher button could open it on the
  screen with the active window instead. The session menu and wallpaper picker
  follow your click too, from the bar, the dock and the desktop.
- **Studio shows contributors' new pictures.** Someone who changed their
  picture on GitHub kept the old one in Studio → About. Studio now looks for a
  new one once a day and shows the saved one until then.

## 0.67.0 — 2026-12-28

New icons for your apps, a lifelike sky in the weather card, blur behind the bar
and Studio, text you can read at any opacity, faster drawing that gives its
memory back, and lighter updates that ask for your password only when they
must.

### New

- **Mandara comes with its own choice of icons.** The dock, the launcher and
  the panels now draw your apps with
  [Colloid](https://github.com/vinceliuice/Colloid-icon-theme), one calm
  set for everything. After this update Mandara switches to it once, and downloads
  it (6 MB) if you don't have it. An icon theme you chose in Mandara stays,
  your other apps keep their icons, and later updates don't touch this again.
  Studio → Themes → Icons has the others, Studio → Maintenance tells you when
  the set is missing and installs it, and new installs can leave it out with
  `--no-icons`.
- **A sky that looks like the weather.** The weather card now shows real-looking
  clouds that drift at two depths, sunbeams, a cratered moon, rain and snow
  near and far, fog and branching lightning. The current hour stands out, and a
  dot marks today's temperature between the day's low and high.
- **Blur behind the bar, its panels and Studio.** What shows through can be
  blurred where the compositor offers it, such as Niri 26.04 or KDE Plasma 6.7.
  Studio → Bars and Studio → Themes have the switches, off by default. Studio's
  sidebar has a blur and an opacity of its own.
- **Take the border off panels.** Studio → Themes → Fine-tune → Style →
  **Panel borders** now removes the outline and the margin inside it, so
  album art and backgrounds reach the panel's edge.
- **The profiles item on the bar opens a menu.** Pick a saved profile from a
  list instead of switching to the next one with every click; the item shows
  the name of the one you picked.
- **Ready for a Music app: Playhead.** Mandara can now set up and update
  [Playhead](https://github.com/edinabazi/playhead), a player for the music
  files on your computer, next to the Files app on a home-folder install. It
  only installs releases that come with checksums, and Playhead's don't yet, so
  it arrives with the first one that does. Then “Music”, “Music player” or
  “Songs” opens it. Leave it out with `--no-playhead`, or switch it off in
  Studio → About; a Playhead you installed yourself is left alone.
- **Mandara's apps have their own tab.** Studio → Applications → Mandara apps
  lists skwir and Playhead, and lets you open, install, update or remove them.
  Newer versions are looked up only when you press **Check for updates**, and
  skwir now shows its own icon everywhere Studio mentions it.

### Improved

- **Text stays readable however see-through you make things.** Turn down the
  opacity of the bar, a panel or Studio, and text and icons get stronger to
  match, in light and dark, over any wallpaper.
- **Studio's title bar belongs to its window.** In every Look it now runs from
  edge to edge, follows the window's corners and meets the sidebar cleanly.
- **Less work for your computer.** The drawing library underneath got faster
  and leaner. In our tests Studio needs less than half the processor work it
  did, opening panels about a quarter less, and the weather card half, with
  the same or less work for the graphics card.
- **Less memory in use.** After opening a few panels, Mandara holds about
  20 MB less graphics memory than before, and the weather card takes almost none
  of its own.
- **Updates download less.** The AI agent, the wallpaper generator and the
  boot theme helper now arrive as small patches, and one that didn't change
  isn't downloaded at all. Full downloads are about a quarter smaller.
- **Updates ask for your password only when the login screen changed.** With
  Mandara Login, every version used to ask, even when nothing about the login
  screen was new. You are asked one last time by this version, which is the
  first that can tell.
- **Fine-tune is easier to find your way in.** Studio → Themes shows one list
  in a clear order: light and dark, colors, style, ink and icons. The times
  for light and dark appear only when you switch on a schedule.
- **Beacon can be smaller and squarer.** Its bar goes down to 240 px, and
  Corner roundness below 1 now applies to the bar and its buttons too.
- **The website reads better on wide screens.** The links at the top of
  [mandara.sh](https://mandara.sh) now stand right after the name, in line with
  the page, and the bar scrolls away instead of staying over what you read.
  Sections lie on sheets that open as you reach them, and the film has a seek
  bar with its time, for the mouse, touch and the keyboard.
- **Opening a page never checks for updates.** About and Plugins now show the
  last answer and how old it is, and only **Check now** asks GitHub. The quiet
  check in the background runs every 12 hours instead of 6, and waits longer
  after a failed try. The contributors on About are read once a day, and the
  plugin store keeps its list for six hours, so a slow connection or GitHub's
  hourly limit gets in your way less often.

### Fixed

- **Icons that are already rounded tiles keep their size in the dock.** The
  dock shaped them a second time, so they came out smaller and lower than the
  folders beside them, with faint marks above them on a light dock. A white
  trash can now has a soft edge there, so you can see it.
- **Memory leaks are closed.** Animated pictures, album art and wallpapers
  no longer leave parts of themselves on the graphics card after they are
  gone, and text and pictures that were still loading when you closed
  something no longer stay in memory.
- **A long search stays in view.** When what you type is wider than the search
  bar, the part around the cursor shows, in every language.
- **Lines break where they should.** Long text follows the rules of its
  language, and a shortened one never ends in the middle of an emoji or an
  accented letter.
- **Tooltips stay with what they describe.** Scrolling no longer brings up the
  tooltip of something that has moved away from the pointer.
- **Color fonts show in color.** Emoji and symbol fonts other than Noto Color
  Emoji are no longer drawn in one color or left blank.
- **Menus open next to their button.** One without room on its side of the
  window now opens on the other side instead of jumping to the corner.
- **One odd message can't cut Mandara off.** A program that sends a D-Bus
  message with parts Mandara doesn't know no longer ends its connection to
  notifications, media players and the tray.
- **btop wears Mandara's colors as soon as you switch its template on.**
  Mandara wrote the theme but left choosing it to you, without saying so. It now
  selects it in btop's settings, leaves a theme you pick in btop later alone,
  and brings back your earlier one when you switch the template off.
- **Mandara Studio always shows Mandara's icon.** Run from a folder instead of
  an installed copy, its window had only a letter in the dock and on the bar.
- **App icons are sharp in Studio.** The Applications page shrank large icons
  crudely, which left their corners jagged.
- **An interrupted app update never costs you the app.** If your computer
  went off at the exact moment an update of skwir was swapped in, the copy you
  had could be lost. It now comes back the next time Mandara looks after it.

### Under the hood

- Drawing does less work for text and for windows with many overlapping parts,
  and a picture from the web is read up to a sensible size.
- The libraries Mandara is built on are up to date, and the AI agent carries
  one text tokenizer instead of two.

## 0.66.5 — 2026-12-27

Five fixes from your reports: touch, screenshots on Niri, app templates,
monitor brightness on NVIDIA and app appearance on NixOS.

### Improved

- **Window mode works from the screenshot toolbar on Niri.** Choosing Window,
  or pressing W, now closes the tool and lets you click the window you want.
  Before, nothing could be picked there, because Niri doesn't say where its
  tiled windows are.
- **App templates explain themselves.** A template you enabled by hand in the
  config file now says that it needs a review, and which command starts it.
  One of the built-in templates you had approved, but that was never installed,
  is now installed by itself, and the same problem is logged once instead of
  over and over.

### Fixed

- **Taps on a touchscreen are no longer lost when your finger moves a
  little.** On the bar, the dock and anywhere else nothing scrolls, a finger
  that rolled a few pixels did nothing at all.
- **A second screenshot is no longer too dark with slow animations.** Taking a
  new picture while the screenshot tool was open could catch the tool itself
  fading out.
- **Monitor brightness works with NVIDIA's driver.** Mandara finds the
  monitor's connection on the graphics card, and only uses it when it is
  certain it belongs to that monitor. Two monitors with the same name, on two
  graphics cards, can now each be set too.
- **On NixOS, other apps follow Mandara's light or dark look, fonts and
  icons.** The Nix package now brings what it needs for that, and Mandara's
  log says so when a system can't pass these settings on.

## 0.66.4 — 2026-12-27

The password field on the login screen holds still while you look at it, and
can stay blank if you like.

### Improved

- **The login screen's password field can stay blank.** Turn off Show the
  placeholder in Studio → Login & Lock Screens → Login → Sign-in, or set
  `show_placeholder = false`. A question from the login itself, such as a
  verification code, always shows.
- **The login screen's switches in Studio work from the keyboard.** Tab moves
  between them and scrolls to the next one, and Space flips it.

### Fixed

- **The hint in an empty password field holds still.** On the login screen it
  hopped sideways each time the text cursor blinked. The administrator,
  keyring and KeePassXC prompts did the same by a hair. Thanks to
  @bit-armando for the report.
- **The login screen's password field is tidier.** In Arabic, Persian and Urdu
  the hint no longer touches the edge and the buttons sit on the left. In
  Ghostline the Enter key stays inside the field while you type, and in
  Meridian the text cursor stands on the line.

## 0.66.3 — 2026-12-27

Mandara needs much less memory for the big moments, and your wallpaper is there
sooner.

### Improved

- **Mandara is lighter.** Starting up, changing the wallpaper, copying large
  pictures and taking screenshots all need much less memory, and the wallpaper
  picker needs a little less.
- **Your wallpaper is there sooner** when Mandara starts, changing it to a
  large photo takes less time, and the picker's previews are ready earlier.
- **Video wallpapers are easier on your computer.** They use about half the
  memory and much less of the processor while they play, and start a little
  sooner.
- **Hadith, Qur'an and Jannah rest when you close them**, and are ready again
  when you open them. Today's hadith shows without loading whole books.
- **The lock screen uses less memory.**

## 0.66.2 — 2026-12-27

Locking the screen again while it unlocks is more dependable, and installing a
plugin that reuses another one's id is safer.

### Fixed

- **Locking the screen while it unlocks always locks it again.** That now
  also holds when the shell can't keep an eye on the lock screen in the usual
  way, and `mandara lock` run during the unlock waits for it instead of
  failing. Thanks to @venator.
- **A plugin that takes over an id starts clean in more cases.** Permissions
  another program had just written to your settings, or an uninstall whose
  record couldn't be saved, could still reach a plugin from another
  repository with the same id. Mandara now takes them back on the settings
  file itself and installs nothing it can't record. Thanks to @venator.

## 0.66.1 — 2026-12-26

Installing themes and plugins and leaving your computer locked are safer, and
Looks keep their clock and cards apart in Arabic, Persian and Urdu.

### Fixed

- **Theme, icon and app archives stay in their own folder.** An archive could
  chain links to write files elsewhere in your home. Mandara now refuses to unpack
  anything through a link. Thanks to @venator.
- **Plugins, pictures and archives keep to their limits.** A plugin's 64 MiB now
  cover all its WebAssembly memories together, an icon or cover can't make Mandara
  read other files or wait forever, and a small archive or compressed SVG can't
  unpack into all of your memory. Thanks to @venator.
- **A plugin can't take over another one's permissions.** A plugin id now belongs
  to the repository it was installed from. One from elsewhere with the same id is
  refused while the first is installed, and after you uninstall it starts without
  the first one's permissions, settings or data, which are kept aside. Thanks to
  @venator.
- **The lock grace period ends when the computer sleeps.** With a grace period
  set, a laptop that slept right after locking itself could wake up and unlock
  without the password. Sleep, or locking the screen yourself, now ends it, even
  in the moment it is unlocking. Thanks to @venator.
- **In Arabic, Persian and Urdu, a Look's calendar no longer covers its
  clock.** The clock, monitor and calligraphy now move to the other side
  together with the cards, in Looks you save or share as well. Anything you
  moved yourself stays where you put it.
- **The desktop's system monitor** keeps its bars clear of Arabic letters.
- **Long messages on the Material login stay on their card.**

## 0.66.0 — 2026-12-26

Sliders move with your music from the start, without touching how it sounds,
your sidebar's tabs get new icons and an Edit action, and panels can have flat
colours or a softer or stronger glass blur.

### New

- **Sliders are visualizers in new installs.** The player's track slider and the
  output's volume draw the music along their own track. Your saved settings stay
  as they are: turn it on or off in Studio → Themes → Components → *Sliders as
  visualizers*.
- **Books, a game controller and a ship** join the icons for your sidebar's
  tabs. Right-click a tab and choose *Change icon*.
- **Edit a sidebar tab from the sidebar.** Right-click it and choose *Edit*: Studio
  opens on that tab, with its name, icon and cards.
- **Flat colours.** Prefer plain fills to gradients? Turn on Studio → Themes →
  Components → *Flat colors*. Fades between pictures and text stay. Thanks to
  @rmia46.
- **Your own glass blur.** In Studio → Bars → *Drop-down panels*, the glass main
  menu and side bars can blur the wallpaper behind them as softly or as strongly
  as you like. Thanks to @rmia46.

### Fixed

- **Music sounds clean while a visualizer is on.** To draw the sound, Mandara
  asked for it in very short pieces, and the sound server then made your
  player and its effects work in steps just as short, which can crackle on a
  busy computer. It now listens at the player's own pace, and lets the output rest
  when nothing plays.
- **Visualizers keep moving when the song changes.** With Easy Effects marked
  as muted, which silences nothing, Mandara believed that nothing was playing,
  and sliders stopped for good if the next song took a few seconds to load.
- Over a bright wallpaper, the moon on your desktop shows its lit side in light
  again, not in the dark colour of the text.
- **The login screen's light colours are easier to read.** The line under the
  password, which also tells you about a wrong password, was dark on dark, and
  the Midnight card's person icon was white on white.
- **The Meridian lock screen stays readable over a dark wallpaper.** Its dark
  text, the password hint above all, sank into the picture.
- The Clock panel's agenda shows whole dates, no longer "Mon 28 D…".
- In Arabic, Persian and Urdu, a sidebar tab's *Move left* and *Move right* now
  move it the way they say.
- **Corniche Dusk's system monitor no longer runs into the music card** on a
  computer with two graphics cards.
- **Clipboard history no longer takes the place of something you just copied.**
  With *Keep from closed apps* on, a copy made while Mandara was putting the last
  one back could be lost. Thanks to @mqrkin.
- **Studio's Bars page is smoother**, as it no longer copies all settings for
  every row it draws. Thanks to @rmia46.
- **Panels open without trembling.** Their content moves with the panel's bounce,
  the glass behind them sits on whole pixels, and springs come to rest once
  their swing can't be seen. Thanks to @rmia46.
- **The foot terminal follows light and dark** with the colour sections that
  foot 1.26 and later read. Thanks to @rmia46.

## 0.65.0 — 2026-12-26

scroll and dwl are supported, which makes fifteen compositors, and every count
in the guides is right again.

### New

- **scroll is supported.** You get everything you have on Sway, plus a pill
  that says whether new windows open side by side or one above another, the
  overview of all your workspaces, and rounded corners and shadows from Studio.
  `mandara setup --compositor scroll` adds the one line it needs to your config.
  Tested with scroll 1.12.22 in test sessions, not yet on real hardware.
- **dwl is supported**, which makes fifteen compositors. Start it with
  `dwl -s mandara` and the bar shows your tags, layout and focused window, with
  as many tags as you use and your own layout symbols. Switching tags and
  layouts from the bar needs dwl's `ipc` patch, and Mandara says so where it
  matters. Tested with dwl 0.9 in test sessions, not yet on real hardware.

### Fixed

- Tags and workspaces with windows stand out from empty ones in the bar
  when app icons are off, and on River, which doesn't say which windows are on a
  tag.
- Studio's previews show the desktop clock in the colour it really has on
  your wallpaper, and "Use the preset's items" on the Bars page is a normal
  button instead of a bar across the page.
- **The numbers are right again.** The wallpaper generator says it has thirteen
  styles, and the guides count the Looks and language packs correctly.
- Studio → Keyboard Shortcuts lists Sway shortcuts from a file included in a
  mode under that mode, and also the ones whose command is a variable.

## 0.64.1 — 2026-12-26

Sliders that move with your music are smooth, take less work and can be tuned,
and the guides are now a searchable wiki too.

### New

- **Tune your moving sliders.** Studio → Themes → Components → Sliders has
  three new settings for sliders that are the visualizer: how often they are
  drawn (every screen refresh, 60 or 30 times a second), how far quiet music
  moves them, and how gently they fall back. The preview there follows all
  three.
- **A wiki.** The guides are now also on
  [GitHub's wiki](https://github.com/theHamdiz/mandara/wiki), split into shorter
  pages, grouped by what you want to do and searchable.

### Fixed

- **Moving sliders no longer stutter.** They followed the sound only as often
  as it arrived, which is about 23 times a second behind an equalizer or on
  a Bluetooth headset, and stood still in between. Their levels now move with
  every frame. In the sidebar they were drawn at half the rate; there they are
  as smooth as in the panels.
- **Moving sliders no longer slow their panel down.** Each frame used to lay
  out and draw the whole panel or sidebar. Now only the slider itself is
  painted again.
- **Visualizer settings say when a slider has taken over.** The media panel's
  own visualizer and the radio's level meter step aside for a slider that is
  the visualizer, and their settings now tell you so.

## 0.64.0 — 2026-12-25

Jay and Pinnacle are supported, Studio has a library of free fonts, there are
three new games, a picture puzzle, a number slide and Minesweeper, sliders can
move with your music, panels read right to left in Arabic, six more parts of
Mandara are plugins, a display change you do not confirm undoes itself, clocks,
dates and emoji follow your language, and every verse and hadith shows whole,
with as many Jannah reminders a day as you like.

### New

- **Picture puzzle.** A new game turns any picture into a jigsaw: a photo of
  animals, flowers, castles or another subject from Wikimedia Commons, one of
  yours, your wallpaper, or the seaside scene that ships with it. Pick from
  12 to 300 interlocking pieces, drag them out of the tray and watch them
  snap together. Commons is contacted only when a puzzle needs a photo. Turn
  the game on in Studio → Plugins → Games.
- **Number slide.** Slide the numbered tiles into order on boards from
  3 × 3 to 8 × 8. Every board can be solved, and each size keeps your best
  time and move count. Turn it on in Studio → Plugins → Games.
- **Minesweeper.** Beginner, Intermediate, Expert or a field of your own.
  The first click always opens an area, and you can ask for fields that
  never need a guess. Turn it on in Studio → Plugins → Games.
- **Jay is supported.** Mandara follows Jay's workspaces and windows and
  switches between them. Jay asks you to allow this in its own config: `mandara
  setup --compositor jay` prints the lines to add, in the way your config is
  already written, also those that turn off Jay's own bar and notifications,
  and the Config doctor checks your Jay config in a hidden Jay without starting
  your programs. Tested with Jay 1.15 in test sessions, not yet on real
  hardware.
- **Pinnacle is supported.** The bar shows your tags under the names your
  config gives them, however many there are. Show several at once, put a
  window on more than one, switch the keyboard layout, reload your config,
  and see its shortcuts in the shortcut sheet. `mandara setup --compositor
  pinnacle` prints the line that starts Mandara from a Rust or Lua config.
  Every display keeps its own tags. Tested with Pinnacle 0.2.2 in test
  sessions, two displays only simulated, not yet on real hardware.
- **A font library in Studio.** Typography → Font library lists the free Google
  Fonts and Noto families, each drawn in its own face. Search, filter by
  kind or script (Arabic included), pick as many as you like and install or
  remove them together. They work in Mandara's font lists right away,
  without a restart. Nothing is downloaded until you agree to browse online.
- **Install your own fonts.** The library also takes `.ttf`, `.otf`, `.ttc`
  and `.otc` files, and `.zip` archives with them. A newer file of the same
  font replaces the one before.
- **Fonts from the terminal.** `mandara msg fonts search`, `list`,
  `install`, `remove` and `sources` do the same, with JSON replies, and
  `fonts install *.ttf` takes the files in the folder you are in. An open
  library in Studio keeps up with them.
- **Sliders that move with the music.** Studio → Themes → Components →
  **Sliders as visualizers** turns the media player's track slider, the
  volume slider, or both into their own visualizer, as bars or a smooth
  wave. Panels showing such a slider leave out their separate visualizer and
  close the gap. Off by default.
- **Six more parts of Mandara are plugins.** On-screen displays, Displays,
  Input devices, Default apps & startup, Automations (your event hooks) and
  Users can now be switched off or removed in Studio → Plugins, like the
  rest. All six are on, so nothing changes until you decide. Switching one
  off stops its background work and leaves your settings, screens, accounts
  and startup apps exactly as they are.
- **As many Jannah reminders a day as you want.** Studio → Plugins → Jannah →
  Reminders sends a fresh verse or hadith each morning, spread evenly between
  two times, or at exact times: add a row for each and set it to the
  minute with the arrows. `mandara msg jannah reminders`
  shows when the next one comes and lets you add and remove times. If you had
  the morning reminder on, it stays as it was.

### Improved

- **A new address: mandara.sh.** The website, the guides and the install command
  now live at [mandara.sh](https://mandara.sh/). Links to the old address still
  lead there.
- **Support Mandara on Patreon.** Studio → About, the website, the README and
  GitHub's Sponsor button link to it beside Ko-fi.
- **Choose digits and calendar for all desktop clocks at once.** Studio →
  Plugins → Clock has *Digits* and *Calendar* for every desktop clock and
  widget. One that has a choice of its own in Desktop widgets keeps it, and
  so do the digits of Hadith, Qur'an and Jannah.
- **You always know which hadith you are reading.** Its reference stays in
  sight while you scroll, *End of the hadith* closes it, and the buttons say
  *Previous hadith* and *Next hadith*. The Qur'an and Jannah do the same, and
  the Qur'an reader names the very verse at the top of the page.
- **A reminder opens what it shows.** Click a Jannah notification to read that
  very verse or hadith in full.
- **Reminders keep their translation.** When a translation could not be loaded,
  for example right after login, the next Jannah reminder tries again by itself.
- **You can tell when the narrators are left out.** Cards, desktop widgets,
  reminders, copied text and copied images of a hadith now say when its chain
  of narrators isn't shown, and one click shows it.
- **One number for one hadith.** The Hadith reader shows its place in the book
  and no second, slightly different count beside it.
- **Hadith in Arabic, down to the reference.** The books of al-Bukhari and
  Muslim have their Arabic names, and a reference reads صحيح مسلم ١٨٠٧أ. You
  can type it that way too, and البقرة ٢٥٥ or ٢:٢٥٥ in the Qur'an.
- **Games in the sidebar.** Every game's sidebar card now has a way to the
  large board and to its settings, and a style of its own: solid, glass or
  no card. A setting hides the two buttons. Sudoku's card names the game, and
  switched-off buttons and small words are easier to read in light themes.
  Searching *game* or *puzzle* under *Add a widget* finds them all.
- **Settings where the widget is.** In Studio's bar and sidebar editors, an
  item whose plugin has settings carries a button that opens them.

### Fixed

- **The website's top bar fits every screen.** On tablets and small laptop
  windows its buttons ran over the name and out of the bar.
- **The website uses your screen.** The homepage and the guides fill at least
  80% of the window instead of a narrow column in the middle of a large one.
- **Arabic menus and panels line up.** The Mandara menu, the media and
  sound panels and their sidebar cards now follow the reading direction in
  Arabic and other right-to-left languages. So do the weather panel, card
  and desktop widgets, whose hours and days start at the right, the
  sidebar's header and its quick toggles.
- **The app grid, drives, prompts and screenshot tools follow Arabic too.**
  The dock's app grid with its *New* badges and menu, the drives panel, the
  prompts for network, keyring, Bluetooth and administrator passwords, the
  screenshot toolbar and the session menu's grid now start at the right in
  right-to-left languages, and the left and right arrow keys move the way
  they point. A size such as “68.7 GB” keeps its order there.
- **The last rows that stayed left to right in Arabic.** The dock's right-click
  menu, its folder stacks and the clipboard start on the right, with the
  magnifier, the icons and the arrow keys on the side you read from. So do the
  desktop calendar's month and next event, the wallpaper picker's controls and
  marks, the colour picker's loupe, and the buttons of a floating panel.
- **Notes read the way they are written.** Lists, quotes and tables start on the
  side their own words start on: an English list keeps its bullets on the left
  in an Arabic interface, and an Arabic one has them on the right in an English
  interface.
- **The colour picker's loupe shows its colour again.** The swatch beside the
  hex code was squeezed to a thin line, and the RGB numbers of lighter colours
  ran out of the card. The swatch has its full size now, and at the smaller zoom
  steps the numbers sit under the code.
- **Arabic counts agree with their number.** The number of apps, drives, files
  and databases now reads “تطبيقان”, “3 تطبيقات” and “31 تطبيقًا”.
- **One wheel step moves a row of chips once.** It went twice as far as it
  should, in the app grid, the clipboard and the Hadith panel. In Arabic it
  could stop the row from moving at all.
- **Degree and percent signs stay at their number.** With Arabic digits, or
  after Arabic, Persian or Urdu words, a desktop widget could show
  “١٦ °٢٠°”. Every weather style now keeps each sign, and the minus below
  zero, at its own number, and so do the weather panel and the main menu.
- **Radio in your language.** The status badge is translated in
  Arabic, German, Persian, Turkish and Urdu, and the favourites start from
  the right side in right-to-left languages.
- **Clearer microphone icon at zero volume.** The icon in a volume slider
  keeps its contrast when the slider is at the very start.
- **No stray marks along the media panel's edge.** Faint dashes could show
  on its right and bottom edges.
- **A long track title fits the lock screen.** It ends in “…” instead of
  running off both sides, and in Arabic the weather comes first from the right.
  The line also keeps its distance from the date above it.
- **The screen locks whatever is playing.** A track with an absurdly long name
  (over 100,000 letters) could keep the lock screen from starting.
- **One Arabic name.** Mandara is «المندرة» in every Arabic text; some spelled
  it another way.
- **Weather widgets in Arabic, Persian and Urdu.** Wind reads “كم/س” again, the
  slash had moved in front of it, and a day's high comes first from the right.
  The line on the round widget no longer runs into its ring in any language.
- **The ring leaves the date alone.** The ring around the desktop clock that
  moves with your music ran straight through the date under it. It now ends at
  one edge of that line and goes on at the other, however long the line is. A
  clock with neither a date nor the weather no longer shows an empty pill.
- **One kind of digits in a date line.** In Arabic, Persian and Urdu a desktop
  clock could show “25 ديسمبر” beside “١٥ رجب ١٤٤٨”. The Hijri date now has the
  same digits as the clock and the other date, in every desktop widget and in
  the Prayer times panel. A Hijri date in Arabic that you turned on in another
  language stays as it is.
- **A Hijri calendar counts Hijri days.** A desktop calendar set to the Hijri
  calendar wrote “Rajab 1448” above the days of December. The month, week and
  moon calendars now show the days of the Hijri month, today's day turns at
  sunset, and all follow your Prayer times correction.
- **Search boxes have room again.** In World clock, Containers, Processes,
  Services and other panels, the text sat right against the magnifier.
- **Desktop clocks speak your language.** Unless Mandara is in Arabic, they
  show Western digits, and outside Arabic, Persian and Urdu only the
  Gregorian date. The depth clock and the Montaza Crimson look used to show
  Eastern Arabic digits or the Hijri date to everyone. Your desktop changes
  once; digits and dates you had chosen yourself stay. A Hijri date you turn
  on is written in your language, such as “15 Rajab 1448”.
- **Desktop widgets read from the right in Arabic, Persian and Urdu.** The
  date under the clock now starts at the right, with the weather at the
  left. The boxes clock's AM and PM, the record player and the focus timer's
  dots follow too, and day numbers no longer fall apart next to Arabic
  letters.
- **The Clock plugin's settings list each row once.** The 24-hour clock,
  seconds and the first day of the week used to appear twice.
- **The emoji picker shows Arabic words only in Arabic.** In other languages
  you see the English keywords. Typing an Arabic word still finds its emoji.
- **Prayer times and world clocks keep Arabic names to Arabic, Persian and
  Urdu.** The prayer panel writes its dates and the prayers' names in your
  language. In those three it names each prayer once in Arabic and no longer
  cuts the Qibla direction.
- **A hadith is never split up.** The Hadith, Qur'an and Jannah panels, their
  sidebar cards and desktop widgets show the whole text in one place, and a
  long one scrolls there. Nothing is folded away or continued elsewhere, and
  each new one starts at its top.
- **No more bright dots in Arabic words.** On the lock screen and in desktop
  widgets, faded Arabic text had a brighter dot wherever two letters join. A
  word is one even stroke now. Emoji in a gradient text keep their colours.
- **Large Hadith, Qur'an and Jannah widgets stay on the screen.** With a big
  text or scale, the heading and the reference could end up outside it. The
  widget now shows as many rows as there is room for, and you scroll the rest.
- **A hadith starts where it starts.** With the chain of narrators hidden, a
  long narration used to open at its first quoted words and end at its last
  ones, so the story before and after them was missing. Now only the names of
  the narrators are set aside, in the Hadith and Jannah plugins alike.
- **You always see who is speaking.** A hadith opens with the one who tells it
  from the Prophet ﷺ, as it is usually quoted: *From Abu Hurayra: the Messenger
  of Allah ﷺ said*. When someone further on says "I" and it could be another
  narrator, such as *I asked Nafi'*, you see the whole text with all of its
  narrators, so nobody's words are taken for someone else's. Every
  hadith of al-Bukhari and Muslim went through a check of this; the other
  collections show the whole text, narrators included.
- **You can tell that a meaning follows.** When the Arabic filled a card exactly
  to its edge, the blank strip under it looked like the end. The first line of
  the meaning now shows there.
- **Shared images are as clear as the panel.** The light behind the ornament
  no longer shows as a brown stain, most of all in light mode.
- **Notifications read from the right in Arabic.** The icon, the text, the
  buttons and the countdown start at the right edge, in pop-ups, the
  notification center and the sidebar. An English message starts there too,
  also when it has an Arabic name or ﷺ in it, and an Arabic message in an
  English desktop has its title above its text.
- **Arabic looks right in the faith plugins.** *Next* stands at the left edge,
  icons and links in the sidebar cards are on the correct side, and one card no
  longer mixes ١٢٣ with 123. Lists of surahs, books and hadith start at the
  right edge.
- **The reading progress widgets are tidy.** The surah's name no longer runs
  into the line below it, and Arabic shows ٪ beside its own digits.
- **Every mark of a verse has its room.** Pause signs no longer run into the
  line above, vowel marks aren't cut off in lists, and a line never starts with
  a pause sign, a full stop, a closing quotation mark or the dash that closes a
  phrase, whatever language the shell speaks.
- **A hadith's grade is readable on every wallpaper.** Its green, amber or red
  in the desktop widget now turns light or dark with the rest of the text.
- **Long texts fit narrow desktop widgets.** Japanese, Chinese and very long
  words go on over the next line, so no letter is cut off.
- **Nothing peeks out under a fading line.** Scrolled partway, a sidebar card
  could show a thin row of dark dots, the feet of the letters, under the soft
  edge of a long text. The edge now covers the last row too.
- **Jannah's arch stays whole while you scroll.** The soft edge of the text no
  longer paints over its gold lines.
- **Jannah notifications show the whole text.** A verse or hadith is no longer
  cut to two lines, in the pop-up or in the list. A very long one ends in an
  ellipsis, and its button says *Read it all*.
- **A reminder never repeats what you are looking at.** With only a few short
  texts to choose from, it could bring the one already on your desktop.
- **No text is cut for its last line.** A verse or hadith only a little taller
  than its card is now shown whole instead of fading out at the very end.
- **Closing marks stay in order in Arabic reminders.** The full stop at the end
  of some hadith was drawn on the wrong side of the quotation mark.
- **Desktop widgets answer to touch.** Drag a long text with your finger to
  read on, and tap a widget to open it.
- **Unplugging a monitor while you test a display change never leaves you
  without a screen.** The countdown ends at once and the profile for the
  displays you still have applies. Without a profile, Mandara turns on a
  connected display, such as your laptop's own, or another one while its lid
  is closed. A monitor you plug in during the countdown now gets its profile
  once you keep or revert.
- **A display change you didn't keep can always be undone.** Studio says
  “Reverting…” until the old arrangement is really back, and offers Revert if
  it couldn't be restored. Closing Studio or restarting Mandara during the
  countdown undoes the change too, and `mandara msg display revert` still
  works afterwards. That now also holds when Studio or Mandara ends while the
  screens are still changing, when your compositor freezes for a while, and
  when you quit Mandara. If Mandara starts while Studio tests a change, your
  saved arrangement and profiles wait until the test is over. If the old
  arrangement couldn't be restored and you like what you see, choose Dismiss
  (or `mandara msg display dismiss`).
- **What you only test is never saved.** *Keep after restart*, *Save as
  profile* and their commands ask you to keep or revert the change first.
- **An unplugged monitor doesn't come back in a mode you never kept.** Some
  compositors remember what you tested on it. Mandara gives such a monitor
  its old settings when you plug it in again.
- **The desktop weather widget follows your wind unit.** It shows m/s or
  knots when you chose them, and rounds as the weather panel does.
- **A monitor that goes dark for a moment keeps its test.** Some do when
  their mode changes, so the countdown waits two seconds for them.
- **Applying a profile during a test keeps nothing you didn't confirm.**
  Displays the profile doesn't mention go back to how they were.
- **A plugin sheet's close button no longer covers what you scroll.** Once
  you scroll, a slim strip at the top holds the plugin's name and the
  button. Every sheet also opens at its top, wherever the last one was.
- **Units and commands read right in Arabic, Persian and Urdu.** The degree
  sign no longer jumps to the other end of “°C، km/h”, `sh -c '…'` keeps its
  order, and sliders in Studio say minutes, seconds, hours and days in every
  language instead of “min”. Wind speeds use your language's units as well,
  such as “م/ث” and “كم/س” in Arabic, in Studio, the weather panel and the
  desktop widget.
- **Paths and options stay whole in Arabic, Persian and Urdu.** Texts with
  `~/.local/share/icons`, `--force` or `.zip` no longer move the first signs
  to the other end, and a file path or a size filled into a text, such as
  “184 MB”, keeps its order too.
- **A shortened Arabic text keeps its lowest dots.** The dots under a final
  “ي” were cut off in titles and in a text's last line, such as in
  notifications, and it read as “ى”. The marks on top of Studio's large
  page titles are whole as well.
- **Long Arabic texts no longer break inside a word.** The descriptions of
  plugins and of the lock and login screen designs ran out of their cards,
  and other long notes did the same in narrow windows.
- **Commands stay in one piece.** A command inside a sentence, such as
  `mandara setup --compositor jay`, is no longer split over two rows when it
  fits on one.
- **Long texts end with “…”.** Cards in Studio, such as plugins, themes, icon
  sets and wallpapers, and in the shell's panels, such as feeds and updates,
  cut them in the middle of a letter. Texts that fit, above all in Hindi
  and Bengali, no longer lose their last words to it.
- **Filter chips stay on the right in Arabic.** When a search left fewer
  chips than fit the row, they could sit at the left until something else
  moved. They go to their place right away.
- **`osd capslock` reads nothing while its pill is off.** With the On-screen
  displays plugin or the lock keys' pill switched off, the command no longer
  looks at the keyboard's lights and answers without a value.
- **skwir installs right after another finishes.** An install or update that
  started just as another ended could be told skwir was still busy.
- **A pill with a title alone shows just that.** `osd show "Backup"` no longer
  adds “Unknown” under it.
- **Plugin details count and date themselves right.** Built-in plugins show
  the version of Mandara they came with, one area of settings reads “1 area”
  and one setting “1 setting”, with the right plural in Arabic too. Long
  names and facts, such as where a plugin fits in, wrap instead of losing
  their end.
- **One notification is one.** The list, the lock screen and the desktop said
  “1 notifications”, and so did single verses, hadith, books, surahs and
  search results, shortcuts, open windows, config problems and lines of a log.
  Arabic and Russian use the right form for each number of them, such as
  “إشعاران” and “11 إشعارًا”.
- **A repeated notification shows how often it came.** Its “×3” was black on
  dark pop-ups.
- **The last notification fits in its panel.** With several cards, or one that
  shows a progress bar, the panel ended before the last card did.
- **“About” in a plugin's settings points back**, to the page it returns to.
- **Marathi calls a surah a surah.** It read “sun” throughout the Qur'an
  plugin.
- **Arabic text sits right.** Vowel marks and the shadda stand on their
  letters, words such as “في” keep the space before them, and quotes,
  brackets, dashes and ellipses stay on their own side of the word, also next
  to a number or ﷺ.
- **Brackets and quotes hold their Arabic word.** They no longer swap sides
  when the word between them is bold, or when your Arabic font has none of its
  own.
- **Arabic settings read from the right throughout.** Hints inside text
  fields, and sentences that open with a program’s name, start at the right
  edge. A switch that is on has its knob at the left, and dialog buttons sit
  at the end of their row. Lists use the Arabic comma, and Default apps names
  every kind of file in your language.
- **On-screen pills are mirrored in Arabic.** The icon is at the right and
  the level grows from there.
- **Filter chips scroll in Arabic.** Plugins and the other chip rows start at
  the first chip and scroll on to the last one; before, a button covered the
  first and the last ones were out of reach. Making the window wider keeps
  the first chip in place.
- **Long Arabic names read whole under their icons.** In the launcher's grid,
  the dock's app grid and its folder stacks, a name on two lines lost its
  first letter and stood beside its icon.
- **A clear sky is no longer an “erase” button.** In Arabic, Persian, Urdu
  and most other languages the weather used the word for clearing a list; it
  now has its own, “Clear sky” in English.
- **“Open” is an action again.** In Arabic, Spanish, French, Hindi, Japanese
  and Chinese, buttons that open something no longer read like an open Wi-Fi
  network.
- **Narrow sidebars.** The tabs at the top fit, or fade out cleanly, instead
  of showing a sliver of the last one, a tab that has faded out can't be
  clicked, and the notifications keep their heading.
- **“Clear” is a button again in German and Turkish.** It named the weather.
- **Sudoku's lines.** Every line of the board shows at any size, where some
  went missing in a narrow sidebar.
- **Sudoku and 2048 from the keyboard.** Ctrl+N shows Sudoku's levels, the
  arrows and Enter pick one, and Escape puts them away. 2048's Keep going,
  New game and Try again work the same way.
- **Game commands.** A key bound to a game's command works the first time,
  while the game is still loading, too, and its answer in the launcher reads
  like any other. One that took too long doesn't run later on its own, and
  what is wrong with a command is said in your language.
- **A new Sudoku.** While you choose its level and while it is made, keys,
  digits and tools no longer change the board it replaces.
- **Sudoku's clock.** It stops while the screen is locked, and once you turn
  away from its card, also when the sidebar is closed or the timer hidden.
- **Saved games.** A Sudoku or 2048 save that can't be read just now is moved
  aside instead of being written over. If that fails too, it stays as it is
  and a notification says so. One damaged value no longer takes your records
  with it.
- **2048's size.** A size set while the game was away counts for a board nobody
  has played on yet, and a size picked in the game stays, whatever the
  setting says.
- **2048's name in Arabic.** It stands at the right edge of the desktop card
  as well.
- **New desktop widgets.** A widget you add takes a free place instead of
  covering the one already in the middle.
- **Plugin covers.** The name under a plugin's cover no longer runs over its
  icon in right-to-left languages.
- **2048 and Sudoku.** Closing and reopening a panel always brings the board
  back with the keyboard ready, and a Sudoku whose clock never ran no
  longer sets a best time.
- **Sidebar tabs in Studio.** A tab's name field no longer covers its icon
  in Arabic, or the number of widgets beside it.
- **The launcher reads from the right in Arabic, Persian and Urdu.** Icons,
  names and badges are mirrored in every look, the search starts at the
  right, and the arrow keys move the way things look. Its built-in commands
  and routines are translated too. The card that installs an app keeps
  names, sizes and folders in order as well, and names in the launcher's
  grid no longer lose the lowest part of their letters.
- **The lock screen and desktop widgets never pick a random font.** When the
  font you chose isn't installed, they use the one the rest of Mandara uses.
  Light Arabic text no longer changes font on systems that only have DejaVu
  Sans, and the lock screen works even without any font.
- **Arabic is set in Alexandria alone.** Mandara no longer uses or downloads
  Cairo. The Montaza Crimson and Raml Line looks switch to Alexandria, and
  Cairo stays wherever you picked it yourself.
- **Short Arabic lines stay on one row.** On scaled displays, a line that fits
  no longer drops its last word to a second one.
- The shortcuts sheet keeps a short group's heading together with its
  shortcuts, and names the Super, Ctrl, Alt and Shift keys when one of them is
  a shortcut by itself.
- On compositors that keep their own settings (KWin, Aqueous, labwc, COSMIC,
  DriftWM, Jay and Pinnacle), Studio's Mandara shortcuts tab no longer claims
  to add them for you. It says where they go instead.
- On those compositors the shortcuts sheet no longer lists Mandara's default
  shortcuts, which did nothing there. On Jay and Pinnacle it shows all of your
  own, and on Aqueous, labwc, COSMIC and DriftWM those that run Mandara. KWin
  keeps its shortcuts to itself, so the sheet says where to find them.
- A shortcut that turns the screens on no longer reads “Turn the screens off”,
  tabbed and stacked layouts are told apart, and a shell command that a
  shortcut runs is always shown as you wrote it. This is for every
  compositor, in the sheet and in Studio.
- `mandara msg panel open` no longer says a panel is open for a plugin that
  has none, such as quick settings. It names the command to run instead.
- Asking for the open windows or displays from the terminal no longer holds up
  the shell when the compositor is slow to answer.
- On DriftWM, Studio and the Config doctor say that Mandara can change the
  compositor's colours, and only after you turn on DriftWM in App themes. They
  used to say it never writes there.
- The Config doctor no longer says the same thing twice about a problem.
- On Jay, the Config doctor in Studio says when Jay keeps Mandara from seeing
  workspaces and windows, and how to allow it, also beside other problems.
- The Config doctor puts the names of settings in your language's own
  quotation marks.
- The Config doctor stops at once when a compositor's checker ends, and ends
  everything a stuck checker started. However Mandara itself ends, with
  Ctrl+C or in a crash, no checker keeps running.
- The ring around a search box that has the focus goes round the whole box,
  magnifier included, and the glow of the chosen window in the switcher fades
  out instead of ending at a hard edge.
- A long shortcuts sheet fades out at the end instead of cutting its last row.
- On those compositors you can switch off the notice about config problems.
- The shortcuts sheet reads right to left in Arabic and the other
  right-to-left languages: columns, rows and titles are mirrored, and
  brackets and slashes sit where they belong. So do the search boxes in
  Mandara's panels.
- The shortcuts sheet lists numbered shortcuts by number, so workspace 2
  comes before workspace 10, and has room for the whole name.
- On wide Studio pages in right-to-left languages, the second column of cards
  starts at the top beside the first instead of far below it.
- The window switcher reads right to left in Arabic and the other
  right-to-left languages.
- Studio → Keyboard Shortcuts no longer offers an empty editor when the
  compositor's config lists no shortcuts.
- Studio and the shortcuts sheet write COSMIC and labwc as those projects do.
- Studio → Displays no longer says that every display is off when the
  compositor reports none to arrange, as in a nested session, and leaves out
  the resolution of a display that has no choice of it.
- The bar's processor and memory figures no longer touch their rings at 100%.
- Studio's home page shows the theme, its mode and your compositor in the right
  order in Arabic, Persian and Urdu.
- In Studio, the reason a setting is locked wraps beside its switch instead
  of pushing the switch over the edge of the card.
- The panels run from right to left in Arabic, Persian and Urdu, down to every
  row, button and arrow: Quick settings, Weather, Sound, Processes, Services,
  Containers, Crash reports, Ports, Updates, Clipboard, Network, Bluetooth,
  Power, Resources, Prayer times, World clock and some twenty more, the views
  of plugins you install, and the dock's menus, app grid and app picker. The
  language list starts at the right too. Versions, codes, logs, graphs and
  player buttons still read left to right. The captions of their tiles are no
  longer cut at the bottom, and the longest ones got shorter words in Arabic.
- In Arabic, Persian and Urdu, a number after “·” or “—” no longer moves over
  to the English name before it, as in “Podman 6.2.1 · 0 running”. Values
  keep their unit behind them, as in “4.5 kB/s” and “2.4 GHz”.
- The bar's shortcuts menu shows its words in your theme's text colour. They
  were black on a dark card, and its first entry had no icon.
- Ages and dates in the panels, Feeds too, use one kind of digits and the day
  and month names of your language, instead of “٤٢ د” beside “0:26” or “23 Dec” in Arabic.
- Time runs from the right in Arabic, Persian and Urdu wherever its steps have
  names: the hours of the weather forecast, the days of Screen time, in its panel
  and on the desktop, the battery history, and World clock's meeting planner with
  the day of every city under it.
- “+2” and “−6” keep their sign on the left in Arabic, Persian and Urdu, as in
  World clock's time differences and “+3 more”. It stood behind the number.
- The Screen time desktop widget names apps like its panel does: *GIMP*, not
  *org.gimp.GIMP*.
- Tailscale shows this device's address on a line of its own. It ran under the
  *Disconnect* button.
- A long folder or disk name no longer pushes a disk's usage and percentage
  out of the System panel and its sidebar card: the name ends in “…” and the
  figures stay whole. A long Tailscale exit node name stays inside its panel.
- The buttons in Backups and App permissions, and *Refresh* in Home Assistant
  and Phone Connect, are as wide as their words, instead of as wide as the
  panel.
- Captions in Eye breaks, Privacy, Prayer times and Screenshot fit their
  place, instead of ending in “…”.
- A dock icon's label steps aside while its stack or menu is open, so the first
  file of a stack is no longer covered.
- The color picker's details change with the language at once, and the mark on
  its black contrast card is readable in the light theme too.
- Text lined up at the right or in the middle reaches its edge in every row.
  Rows that went on below stood a few pixels short of it.
- The dot that marks the running compositor in Studio shows in the light
  theme too.
- **Studio shows the video memory Mandara really uses.** On AMD graphics whose
  memory other programs keep full, such as local AI models, the figure in Studio
  and in `mandara msg diagnostics memory` climbed for hours, up to 933 MiB when
  235 were in use. The driver counts some memory again each time it moves; that
  part is left out now.

### Under the hood

- **The lock-key watcher ends when nothing shows it.** With on-screen
  displays or their lock keys off, its thread stops instead of idling.

## 0.63.0 — 2026-12-24

About lists every recent contributor, Update all stays in the shell, video wallpapers follow the GPU, and the bar gains a shortcuts menu, edge menus, per-item capsules, a visualizer and a preset switcher.

### New

- **Shortcuts on the bar.** Right-click can open a menu you arrange in
  Studio → Bars: built-in shortcuts, saved profiles, and your own programs.
- **Hover menus on screen edges.** Studio → Bars → Edges & corners can add
  a menu that opens when the pointer rests on an edge.
- **A capsule on one bar item.** Studio can put a capsule under a single
  widget without turning capsules on for the whole group.
- **Bar visualizer.** An opt-in bar item that draws the live audio spectrum.
- **Preset switcher.** Profiles & backups now has a bar item: click to apply
  the next saved profile.

### Fixed

- **About lists every contributor.** Studio → About refreshes GitHub’s list
  and also includes recent commit authors and co-authors, so people who
  joined in the last few days show up. Long lists use compact rows, search,
  and *Show more*.
- **Update all stays in Mandara.** Updating every source from the Updates
  panel or `updates run` runs in the shell, with progress and Mandara’s
  password dialog. It never opens a terminal. `updates apply all` updates
  the system sources only; Cargo is included by `updates run`. A machine
  that has never installed a Cargo program still updates everything else.
  A Cargo list that cannot be read is still reported.
- **Video wallpapers follow the GPU.** Auto plays a codec this GPU can
  decode in hardware and converts only when it must. Polaris and other
  cards without AV1 decode use H.264 or VP9, and VA-API keeps the CPU
  quieter. A covered or fullscreen desktop drops the decoder at once.
- **Turned clips stand upright.** A video tagged with a display rotation
  plays, and its poster and thumbnail match, the way a phone recorded it.
- **The bar visualizer rests when the bar hides.** Auto-hide and `bar hide`
  stop its spectrum capture until the bar comes back.
- **A video that only plays from its cached copy keeps playing.** If the
  original clip cannot be decoded, the desktop opens that copy. Choosing
  another wallpaper while a conversion is being checked keeps the newer
  choice. If that newer choice is refused, the finished clip can still
  become the wallpaper. A covered desktop also stops the playback check.
  Auto counts a codec only when the GPU can decode it. A clip you chose
  still becomes the wallpaper if its conversion retargets, a file replaced
  in place converts again, and a clip that no longer needs converting
  under the current codec is left as it is. A codec change while that
  check is running is checked again. Choosing a clip checks it again if
  the codec changes while that choice is still being read.

## 0.62.3 — 2026-12-23

Updating Mandara Login works on system images with a read-only `/usr`.

### Fixed

- **Updating the login screen no longer fails on read-only systems.**
  When your package or system image installed Mandara where only root can
  change it, the login screen update now runs that copy directly. It no
  longer stops with "install: cannot create directory
  '/usr/local/lib/mandara'".

## 0.62.2 — 2026-12-23

Third-party plugin buttons keep their themed fill and button design on hover.

### Fixed

- **Plugin buttons no longer wash out on hover.** Hovering an accent or
  styled button in a third-party plugin view used to overwrite its fill
  with a faint neutral tint (leaving white text on a pale grey pill in
  light themes) and clobber non-classic button designs. Classic plugin
  buttons now apply their blended hover tint, and `control` no longer
  overrides button hover styles set by `buttons::designed`.

## 0.62.1 — 2026-12-23

Mandara Login stops asking for an update on packaged and image-based systems,
and a refresh leaves another greeter's command alone when its greeting only
looks like Mandara. Apps started from Mandara keep running when the shell
stops, and screenshots no longer wait for a monitor that is switched off.

### Fixed

- **Mandara Login no longer looks out of date on packaged and image-based
  systems.** When your distribution's package (or your system image) puts
  Mandara somewhere only root can change, the login screen now runs that
  copy directly. Studio and the shell stop saying the login screen runs an
  older copy of Mandara, and **Update login screen** works on systems
  where `/usr/local` is read-only. Login screens that already use their
  own copy keep it.
- **A refresh no longer mistakes another greeter for Mandara Login.**
  Text in a greeting, including a greeting with `=`, escaped spaces, or
  the path of a Mandara login config, is not treated as the program greetd
  starts. A renamed Mandara program after Cage's `-m last` is still
  recognized.
- **Apps opened from the launcher stay open when Mandara closes or
  restarts.** Each launched app now starts in a session of its own and
  joins the shared `mandara-launched` cgroup for launched apps, under
  systemd's `app.slice`, before it starts. When that placement succeeds,
  stopping Mandara, including when it runs as a systemd user service,
  leaves the app and the programs it started running. If the cgroup can't
  be used, the app still starts and Mandara logs a warning. **Own systemd
  scope per app** works as before. Thanks for the report (#427).
- **Screenshots finish while a monitor is switched off.** A full-screen
  screenshot and the snipping tool used to wait until a monitor turned off
  with DPMS came back on. They now capture the monitors that are on. Taking
  a screenshot of one named monitor works as before. Thanks for the report
  and the suggested fix (#428).

## 0.62.0 — 2026-12-22

The launcher can search your whole home through skwird.

### New
- **Files from skwird.** When skwird, the file index behind skwir, is
  running, the launcher's file search adds the best matching names from
  your whole home, not only Documents, Downloads and the like. They join
  below the result you have selected, so it never moves, and hidden
  folders and `node_modules` stay out. Without skwird the launcher works as
  before. Turn it off, or let the launcher start skwird, in Studio →
  Launcher → Search providers.

## 0.61.1 — 2026-12-20

Forgetting a paired phone no longer closes the shell.

### Fixed

- **Forget… in Phone Connect no longer crashes the shell.** Clicking
  **Forget…** on a paired device, or **Cancel** in the confirmation that
  follows, made the bar, dock and wallpaper disappear before the
  confirmation could show. Both buttons now just open and close the
  confirmation, and a new check keeps any other panel button from making
  the same mistake. Thanks to @limankotovic-byte for the report and the
  diagnosis (#423).

## 0.61.0 — 2026-12-20

The changes in this release, taken from its commit history.

### Changes

- Show a file in its folder with Ctrl+Enter.

## 0.60.0 — 2026-12-20

The Updates widget now also looks after the tools you installed with
`cargo install`. Window mode in the screenshot tool only offers the
windows you can see, so hovering one window no longer lights up the whole
screen, the Russian translation reads more naturally, and the launcher can
show a file in its folder.

### New

- **Cargo packages are checked for updates.** The Updates widget reads
  `cargo install`'s own record (`$CARGO_HOME/.crates2.json`) and compares
  each crate with the newest stable version on the crates.io sparse index,
  listing the outdated ones beside the other sources. Updating them runs as
  its own password-free job — `cargo install-update -a` when that tool is
  installed, otherwise `cargo install` per crate, keeping the features,
  binaries and examples each was installed with — with the same progress
  card, or in your terminal when the Updates setting says so (the terminal
  path needs `cargo-install-update`). The panel's **Update all** includes
  Cargo; `updates apply all` updates the system sources only, with Cargo as
  its own command. A **Cargo packages** toggle under Studio → Plugins →
  Updates turns the check on or off.
- **Show in folder from the launcher.** Press Ctrl+Enter on a file or folder
  you found to open the folder it is in, with it selected, in the file
  manager that answers for your desktop. If you have the launcher's keyboard
  hints on, they show the shortcut while a file is selected.

### Fixed

- **Window mode highlights only the window under the pointer.** Windows
  on another workspace, or on a hidden special workspace, kept their place
  in the picker, so on Hyprland a full-size window there could light up the
  whole screen when you hovered or clicked a window beside it. Window mode
  now only offers windows you can see, keeps up when a special workspace
  is shown or hidden, and on DriftWM still offers every window on screen,
  whichever bookmark it sits near. (#417)
- **Russian translations.** Untranslated task-light labels,
  machine-translated phrases and inconsistent terms around Looks, Studio
  and the login screen are corrected across the shell and the login
  screen.

## 0.59.3 — 2026-12-20

The libraries Mandara is built on move to versions without known security
problems.

### Under the hood

- **Newer libraries with security fixes.** The engine that runs third-party
  plugins and two other libraries move to versions without known
  vulnerabilities, and Mandara's lockfiles are now checked every week.

## 0.59.2 — 2026-12-20

Picking a window for a screenshot on Niri now means clicking the window you want instead of drawing a region around it.

### Fixed

- **Picking a window on Niri.** The Window tile now uses Niri's pointer pick
  (click the window you mean) instead of opening Niri's screenshot UI, and
  captures that window by id. The capture is still saved, copied, piped and
  announced by Mandara in your format, folder and file name.

## 0.59.1 — 2026-12-19

The website gets a new film with a proper player, and Mandara's website
and README now point to skwir, its Files app. Picking a Look now clears
the desktop first, so its widgets no longer cover or double yours, and the
shell no longer stops when it runs short of open files.

### Improved

- **A Look starts from a clean desktop.** Picking a Look takes away the
  clocks, dates, monitors, progress, visualizers, decorations and media
  and calendar cards that were there and then puts its own, so its widgets
  no longer land on top of yours or next to copies of them. Notes, to-dos,
  photos, weather and plugin cards stay where they are. Your setup from
  before your first Look comes back with *Restore my look*, and what you
  changed while a Look was on is saved as a Look of your own before the
  next one goes on, from Studio or from `mandara msg look apply`.
- **A new film on the website.** The homepage now plays *Presenting
  Mandara*, a 2:47 tour with its own soundtrack: the eleven compositors,
  Looks, themes, all twenty bar presets, the wallpaper picker and its ten
  GPU transitions, the launcher and its looks, the desktop menu, the
  sidebar, media, plugins and Studio. Its player has the buttons you know:
  play and pause, mute and unmute, and full screen (or double-click the
  film). Click anywhere on the film or press Space to play or pause it.
- **skwir on the website and in the README.** The install section now
  introduces skwir, Mandara's Files app, with a link to
  [skwir.org](https://skwir.org/), and the README links skwir's repository
  where it first mentions it.

### Fixed

- **The shell no longer stops when it runs short of open files.** It
  could restart while you browsed Studio's themes: its open-file limit was
  the session's small default, and at that limit a message from the
  compositor arrived without the file it carries, which ended the shell's
  connection to the display. The shell now uses the system's full limit,
  the apps, terminals and links you open from it keep the usual one, and
  the journal names the kinds of files that pile up if the count ever
  climbs high.

## 0.59.0 — 2026-12-19

skwir, the Files app, now installs only when it's genuinely signed,
updates by downloading just what changed, opens and saves files for your
other apps, and runs from a terminal; apps that follow Mandara's colours
now match its selection colour too; and window screenshots work on Niri.

### Improved

- **skwir arrives signed and in smaller downloads.** From skwir 0.10.0,
  Mandara installs a skwir release only when both of its signatures check
  out (Ed25519 and the post-quantum SLH-DSA). Updates download just the
  files that changed since your version when skwir publishes them, and the
  smaller `.tar.zst` otherwise. Mandara's copy also brings skwir's file
  chooser to apps that use the desktop portal, from your next login (a
  portals configuration of your own is left alone), puts `skwir` and `skw`
  in `~/.local/bin`, and restarts skwir's search engine after each update.
  Removing skwir takes all of that away too.
- **Apps follow your selection colour.** The desktop colours Mandara shares
  with apps such as skwir now include `selection` and `selection_text`, so
  selected files and text match your theme.

### Fixed

- **Window screenshots on Niri.** Niri doesn't say where its tiled windows
  are, so picking a window did nothing and `screenshot window` failed with
  "the compositor did not report a focused window geometry". The focused
  window is now captured by Niri (25.11 or newer) and then saved, copied,
  piped and announced by Mandara in your format, folder and file name
  (Niri copies it to the clipboard even with Auto-copy off, so it's always
  copied). Picking a window opens Niri's own screenshot UI instead, which
  delivers the capture itself: it always copies it, saves it to your Mandara folder
  as PNG when saving is on and where Niri's `screenshot-path` says when
  it's off (Ctrl+C there copies without saving), and skips the screenshot
  pipe.

## 0.58.0 — 2026-12-19

The equalizer gains a Rock preset, and its automatic preamp now keeps loud
curves from clipping.

### New

- **A Rock preset for the equalizer.** Punchy lows and bright highs with
  slightly lower mids, next to the other built-in presets. A preset of your
  own already called Rock is kept as "Rock 2" (the first free name), and
  the outputs that used it follow; commands and skills that name Rock now
  pick the built-in, so point them at the new name to keep yours.

### Fixed

- **The automatic preamp covers neighbouring boosts.** Raising two bands
  next to each other lifts the curve between them above either band, so
  the automatic preamp could leave the sound clipping. It now lowers the
  volume by the curve's real peak, at whichever sample rate your sound
  runs.

## 0.57.0 — 2026-12-18

Every Look's slower animations now settle in about a third of a second;
searching Files, File manager or Folders in the launcher finds skwir, in
your language too; the resource check no longer passes on a reading it
could not take; a burst of notifications always ends on the newest one;
searching in the launcher takes less work; Mandara wakes the processor less
often while idle; the desktop shows up sooner after you log in; the media
controls keep up when a player freezes; setup works with more Hyprland
configs; plugins open their settings where you click them; clicking a
secured Wi-Fi network in the network panel asks for its password again; and
desktop widgets can keep moving behind your windows, when you ask them to.

### New

- **Files finds skwir.** With the skwir file manager installed, typing
  *Files*, *File manager* or *Folders* in the launcher ranks it alongside
  apps with that exact name (one you open more often can still come
  first), in every launcher look, in English and in the language you use
  Mandara in, even where skwir's own entry isn't translated. An open
  launcher picks up your language's words as soon as its translations
  finish downloading. Keep another file manager? Switch it off with
  *Find apps by everyday words* in Studio → Launcher → Search & results,
  or `mandara msg launcher synonyms off`; skwir then answers only to its
  own name, keywords and desktop id (`org.skwir.skwir`). Studio → Applications → Defaults offers skwir
  for folders like any other file manager, and nothing changes when it
  isn't installed. (#373)
- **Plugin settings without leaving the page.** In Studio → Bars, click a
  plugin on the bar, on a sidebar tab or in either list and choose Settings
  to change it right there. Details opens in place too, from every page.
- **Desktop widgets can keep moving behind windows.** Studio → Desktop →
  Widgets → *Animate while covered* (`desktop.widgets.animate_while_covered`,
  off by default) keeps the widgets and their audio visualizers sampling and
  drawing while tiled or fullscreen windows cover the desktop, so the
  visualizer no longer freezes in its last frame under a full tiling layout.
  Where the compositor holds back frames for a covered desktop, they move
  at a reduced rate, at most about 10 frames a second. Covered widgets
  still rest while the screen is locked or off, and live wallpapers and the
  online feeds still pause under windows. Thanks to @type3demo (#318).

### Improved

- **Brisker animations in every Look.** The Default, Smooth, Bouncy, Corniche
  tide, Felucca drift, Mercury and Raindrop motion presets, and the Looks that
  use them, now settle in about 0.3 s instead of up to half a second, with the
  same feel: Smooth still never bounces, Bouncy and Raindrop still swing past
  and back, and Felucca stays the gentlest. The Swell, Drift, Liquid, Drop and
  Snap window animations and the dock's minimize answer are quicker too. If
  you were on one of those presets, it moves to the new pace by itself, once;
  your own tuning, and the spring in your own Looks, stays as it is.
- **Quicker launcher search.** Ranking the results no longer repeats the
  same work for every comparison, which helps with many apps installed.
- **Fewer wakeups while idle.** Watching Caps Lock, Num Lock and the
  keyboard backlight for the on-screen displays wakes the processor far
  less often.
- **Quicker first start after boot.** Mandara reads the installed fonts in
  parallel, so with many fonts the wallpaper and the bar appear sooner.

### Fixed

- **The newest notification shows in a burst.** When many changed at once
  while the desktop was busy, the last change could stay hidden until the
  next notification.
- **One frozen media player no longer stops the others.** A player that
  doesn't answer, or that sends a flood of changes at once, could leave
  the media controls stuck on an old track. A silent player is now left out
  for a while, and album art that failed to load is tried again.
- **`mandara setup` on a Hyprland config split into files.** Files loaded
  with `require("./config.d/binds")` are found as Hyprland finds them, with
  or without `.lua` or as a folder's `init.lua`, shortcuts included. One
  that can't be found is skipped with a warning instead of stopping setup.
- **Secured Wi-Fi networks ask for their password.** Clicking a network
  you hadn't joined before saved it as a hidden open network, which then
  failed at once without asking for a password, on every click. Mandara
  now joins through one of the network's access points, so the password
  dialog opens, and passes over such broken saved networks. A network you
  saved as secured is never joined through an open one of the same name.
- **A desktop visualizer with no wallpaper set keeps moving.** With no
  wallpaper picture, a playing audio visualizer stood still while Mandara
  kept waking up to draw it, wasting processor time. It now draws over the
  plain background like the other widgets.

### Under the hood

- **Donate crypto.** The website and README now list Bitcoin, Ethereum,
  Solana and BNB addresses for supporting Mandara, each with a QR code and
  a copy button; on the website each also opens in your wallet.
- **Stricter `cargo xtask resource-check`.** A value it can't read, or a
  shell that exits while it is measured, now fails the check, and it prints
  the idle wakeups per second.
- **The desktop's audio ring and visualizers wait for the compositor.**
  When a frame is due but the compositor hasn't taken the last one yet (it
  often holds back frames for a covered desktop), they now sleep until it
  can, instead of waking the desktop renderer over and over.

## 0.56.0 — 2026-12-18

The AI Shell Agent, the wallpaper generator and Boot look become optional
companion programs, so Mandara itself gets smaller; the wallpaper picker
gains two layouts, Rays and Arc; Studio's Components presets double to ten,
each with its own personality, from glossy glass to fine hairlines and soft
sunken wells; MangoWM's overview settings in Studio now change the overview
you open; apps that draw their own controls, such as skwir, now wear your
colors, light or dark, and follow every change; and more of Studio's pages
are now built-in plugins, on by default, that you can switch off in
Studio → Plugins without losing a setting.

### New

- **Two new wallpaper picker layouts: Rays and Arc.** Rays fans your
  wallpapers out from a hub at the top of the screen in long wedges, the
  focused one widest and pointing straight down, and turns the fan as you
  move. Arc lines them up as tilted cards along a gentle curve at the
  bottom, under a large preview, over the focused wallpaper softly blurred.
  Both work with the keyboard, the scroll wheel and the mouse, filter as
  you type, and keep Wallhaven, Match colors and Generate. A click picks
  the wedge or tilted card exactly where it is drawn, End and Home glide
  over the last few wallpapers instead of spinning past blank ones, and on
  a small screen at the largest size Arc's cards shrink so its preview
  keeps its room; on a very small screen Arc leaves the preview out and the
  focused card is the one you click. The thin dark lines between rays
  aren't part of either ray, a ray or card still loading shows its shape,
  and Arc's preview applies the wallpaper it is showing, nothing before
  its picture appears; its thumbnail stays until the sharper picture has
  loaded. Without the preview, Arc's cards show their video and generated
  badges. Long names under Arc's cards are cut short to fit, the rays at
  the edges glide in instead of popping up, and at small sizes the fan
  reaches all the way to its sides, as Arc's cards do on very wide
  screens. Pick one in Studio → Wallpaper →
  Picker → Layout. (#325)
- **Ten component presets instead of five.** Studio → Themes → Components
  adds Glass (glossy pills with a rim of light and a thin rail), Hairline
  (fine lines: underlined fields, tabs, a slim switch), Soft touch (raised
  buttons and knobs over sunken fields and cards), Playful (leaf-shaped
  buttons, bouncy toggles and dotted meters) and Blocks (square buttons and
  switches, steps and crisp corners). They bring new designs you can also
  pick one by one: Glass and Leaf buttons, Slim and Squared toggles,
  Underline and Inset text fields, Tabs for choices, Dots and Thin rail
  progress, and Inset cards. Each preset tile now shows its card corners
  and style too. Classic stays the default, so nothing changes until you
  pick one. (#326)
- **Your colors in apps that draw their own controls.** The shell now
  writes its palette to `desktop-colors.toml` in your session's runtime
  folder, so apps such as skwir wear your theme, light or dark, and follow
  every change. Text stays readable, the file disappears when Mandara
  stops or you log out, and you can switch it off in Studio → Templates →
  Mandara apps → Desktop colors or with
  `mandara msg theme desktop-colors off`. For #397.
- **A ten-band equalizer, with nothing else to install (#376).** The new
  Equalizer plugin (opt-in, in Studio → Plugins) shapes everything you
  hear through PipeWire itself. Pick Flat, Bass boost, Vocal, Night,
  Treble boost, Loudness or Laptop speakers, move the bands to make your
  own, and save, rename, import or export them as small preset files. Give
  your headphones and your speakers their own presets, and the curve
  follows when you switch. The bar panel shows the response curve, and an
  automatic preamp keeps boosts from clipping. It's also in Studio → Audio
  & Media, in the launcher, and in `mandara msg equalizer on|off|toggle|preset|status`.
  Off, nothing runs at all.
- **Privacy center is a plugin.** Studio → Privacy now belongs to the
  Privacy center plugin, on by default. Its page starts with what shows
  your privacy indicators, with the Privacy chip's switch right there and
  a note when the chip isn't on your bar. Switched off, Mandara stops
  watching your microphone and camera, and your screen too unless
  Presentation mode is set to follow screen sharing (then sharing still
  shows its notice) or you switch on Notifications' new "Watch for screen
  sharing" (then sharing is still watched, quietly, so do not disturb
  starts for any app that shares your screen). That switch is off until
  you turn it on, also after an upgrade or when applying an older
  profile. "While sharing the screen" keeps its place and value: it
  quiets for Mandara's recorder and for any sharing that is watched. The
  page says which of these still watches, its indicators line says
  whether anything is watched at all, and the plugin's details list what
  it reaches (the sound server, the process list and the screen-sharing
  portal). When the running shell is older than Privacy center, Studio
  says so and offers to restart it, instead of showing a switch that
  wouldn't stop the watching there. Switching the plugin off and on again
  quickly no longer leaves the indicators showing a device as free while
  it's in use, or announces it as released. Screen sharing is believed
  only from the desktop portal itself and from the app that started the
  share, so another app can no longer fake a share to silence your
  notifications or end a real one to show them on the shared screen, and a
  restarted portal starts from scratch. Turning on Presentation mode's
  screen-sharing switch during a share now announces it, so its "stopped"
  notice has a start, and a share that starts and stops in a blink can't
  leave do not disturb stuck on or off: when the notification service
  can't be reached, Mandara keeps trying, waiting longer each time, until
  it can. Shares from apps that don't name their request are seen too, and
  a share from an app on the "Never report" list still turns on do not
  disturb, while staying out of the indicators. A screen-sharing request
  can no longer be pushed out by requests from another bus connection
  (each connection has its own allowance, so a request is only turned
  away when dozens of connections are all waiting at once), and requests
  nobody answered
  are forgotten after an hour even on a busy system, so they can't block a
  new one. A share is still seen when it's granted after all, even if
  the app tried to close its picker first and the close failed, came
  before the portal had set the picker up, or didn't wait for an answer;
  a picker the portal confirms closed frees its place at once. A picker an
  app closed without waiting for an answer is the first to give up its
  place, so it can no longer push out a picker that's still open or get a
  new share turned away. Switching Privacy center off during a share, while
  Notifications still watch the screen, hides the share without saying it
  stopped, and a microphone or camera that stops being watched while in use
  is no longer announced as released. When the notification service applies do not disturb, it uses the
  newest sharing state the shell has seen rather than the one from when the
  change was sent, so a share that ends just as it starts can't hide your
  popups afterwards, or let them through during the next share. The shell
  hears about a share a moment after it starts, and while the notification
  service can't be reached it tries again after up to 30 seconds, so a
  popup in that time can still show. If the camera or microphone watcher can't start,
  its indicator clears and Mandara tries again the next time you change a
  privacy setting. The screen-sharing settings now
  say that they apply to shares that start while they're on and the shell
  is running. Offline mode stays where it is and keeps its setting, so
  switching the plugin off never takes Mandara back online. Mandara now
  has 91 built-in plugins. A plugin you installed yourself whose id is now
  a built-in plugin's (like `privacy-center`) still can't load, but no
  longer goes missing without a word: Studio → Plugins → Develop →
  Validate lists it, wherever it is installed, with the rename it needs,
  and the shell's log says so once. (#327)
- **Window switcher is a plugin.** Alt+Tab and Studio → Window Switcher
  now belong to the Window switcher plugin, on by default. Switched off,
  an open switcher closes, its saved previews are let go and Alt+Tab stays
  bound but opens nothing (the page's offer says so), while your Alt+Tab
  binding and switcher settings stay put for
  when you switch it back on. Switching it off also stops any previews
  still being copied and ignores keys the closing switcher still gets,
  and switching it off and straight back on from Studio restarts it in
  the shell: the old switcher closes and its previews go, without writing
  the switch, so a plugin you switched off in the shell meanwhile stays
  off. Backups and App permissions, switched off and straight back on,
  carry on as they were, so a backup can't run twice, and a plugin you
  have to switch on yourself that you switch on, off and on again quickly
  ends up on. A restart the shell didn't take, because it was busy or away, is
  sent again until it does. A shell older than this Studio gets the plugin
  lists as before, and with Window switcher off, Studio → Window Switcher
  says such a shell still opens the switcher on Alt+Tab and offers Restart
  shell, instead of promising Alt+Tab opens nothing. That Restart shell,
  like Privacy's, restarts only the shell it warned about: if another
  shell took its place meanwhile, or the shell updated itself, Studio asks
  that one instead. Screen time keeps its place on the page,
  now in tidy grouped sections. Mandara now has 92 built-in plugins. (#328)
- **Profiles & backups is a plugin.** Studio → Profiles & Backups now
  belongs to the Profiles & backups plugin, on by default. Switched off,
  Studio stops keeping your recent changes and lets go of the copies it
  held for Undo, `profile …` commands wait for the plugin and Home says
  so. Your saved profiles stay where they are, Reset a page stays on the
  page (it says the page is back to its defaults, without offering an
  Undo it couldn't give), and backing up or resetting from the terminal
  always works. Applying a profile or importing settings can't switch the
  plugin off, so it never costs you the Undo for that very change, and an
  import still being read when you switch the plugin off is dropped
  instead of replacing settings you can no longer undo, even when you
  switch it back on before the import finishes. A dropped import takes
  its backup with it, so your older backups stay as they were, and
  `config import` from the terminal saves edits that haven't reached the
  disk yet before it backs up your settings.
  Mandara now has 93 built-in plugins. (#329)
- **Performance is a plugin.** Studio → Performance now belongs to the
  Performance plugin, on by default, and reads as three tidy sections:
  the shell's live figures, Studio's own usage, and Restart or Quit.
  Switched off, even while you're on the page, it stops measuring at once
  and lets go of its graphs (a reading still on its way is thrown away,
  even if you switch it straight back on, and Home's Shell status keeps
  its last figure instead of blinking "Not running"; switched off while
  Home shows, Home keeps its CPU trend but Performance, back on, graphs
  nothing older than that last figure, nor a reading still on its way),
  then offers the plugin, while Restart and Quit stay right there and
  `diagnostics …` keeps answering for bug reports. Mandara now has 94
  built-in plugins. (#330)
- **Maintenance is a plugin.** Studio → Maintenance now belongs to the
  Maintenance plugin, on by default. Switched off, opening the page no
  longer checks your installation or measures caches, Studio lets go of
  the last results right away, and the page offers
  the plugin, with Back up now and Factory reset still right below it,
  along with what the last backup or reset did (or why it failed). A
  repair, download or removal still running finishes the step it's on,
  then stops and says so (a Hadith library download is handed to the
  Hadith plugin as it starts, and goes on in its panel); a step that
  changed files still tells the plugin that uses them (a removed Qur'an
  download leaves the Qur'an panel too).
  A Qur'an download stopped after its text keeps the text, the Qur'an
  panel reads it without downloading anything, and Studio offers Resume
  for the meaning. A check already running when it goes off finishes in
  the background and its results are dropped.
  Switching it off and straight back on from the terminal still lets go
  of the old results, even with unsaved changes in Studio, a switch-off
  saved by another program meanwhile or the same plugin switched off and
  on in Studio at that moment, while a factory reset, a restored backup
  or a config repair leaves a running job alone. Downloaded models and your backups stay where they
  are. Mandara now has 95 built-in plugins. (#331)
- **Typography is a plugin.** Studio → Typography now belongs to the
  Typography plugin, on by default. Switching it off never changes a
  font: the shell keeps your choices and the page shows them under the
  plugin's offer, while automatic System font sync to your other apps
  stops, even a sync already on its way (after the group of apps it is
  on), so it never puts back fonts you changed since (`mandara msg fonts
  sync` still syncs them when you ask). Fonts it set in a group it never
  reached are still put back when you turn sync off, even if it stopped
  mid-write (in a Flatpak app's fonts too), and a restore that has
  started finishes. Families long enough to make a Fontconfig file over
  4 MiB get no file, and one that size an older Mandara wrote is still
  put back, while any other that large is refused without being read. If Fontconfig needs
  your permission, the page still offers to grant it while the plugin
  is off. Mandara now has 96 built-in
  plugins. (#332)
- **Motion is a plugin.** Studio → Motion now belongs to the Motion
  plugin, on by default, and its presets sit in a cleaner grouped layout.
  Switching it off never changes how your desktop moves: what you chose
  keeps applying, the preset commands stop, and the accessibility
  switches, the dock's animations and the window animation style and
  speed stay right on the page. A shell still running from before the
  update keeps answering the preset commands, and the page says so,
  with Restart shell, which restarts only that shell: one that took its
  place meanwhile is asked again instead. Mandara now has 97 built-in
  plugins. (#333)
- **App templates is a plugin.** Studio → Templates now belongs to the
  App templates plugin, on by default, with its setup switch and Apply
  button grouped at the top of the page. Switched off, Mandara stops
  writing your palette into other apps, which keep the colours they
  already have: an update already waiting or under way stops before its
  next app, never between one app's files (a template or setup command
  already running finishes). `mandara msg theme apps disable` still undoes
  the template you name, and only that one, by your settings as the undo
  starts: a template you switched back on meanwhile is left applied, and
  the command says so (its `enabled` now tells which), and setup commands
  you switched off meanwhile don't run. If App templates comes back on
  first, its export does the undo and the command reports how that went.
  An undo the shell didn't get to finish, or one left waiting for setup
  commands, is done when the shell next starts or when you allow commands
  again. Repeating the command for a template already undone no longer
  rewrites Mandara's records, and while 128 different templates already
  wait to be undone, another one is refused as busy rather than queued
  (one already waiting is still taken). With App templates off and
  nothing ever applied, the shell starts nothing for it at all. Turning off
  a built-in app theme (such as GTK) takes back its files once App
  templates is on again. Clicking "Run template setup commands" itself
  now flips it too. Screen readers hear the name of every switch on
  the page, and of the remaining Studio switches (Network, Bluetooth,
  Applications' autostart, the Users editor and a plugin's permission
  switches) too, and the Locked switch on your own account no longer
  offers an action it can't take. Mandara now has 98
  built-in plugins. (#334)
- **Date, time & location is a plugin.** The clock side of Studio → Date,
  Time & Location now belongs to the Date, time & location plugin, on by
  default. Switching it off never changes your clock: the formats and
  time zone keep applying, and the bar clock's Show seconds and Date in
  the bar stay, while the system clock controls, the formats, week
  numbers, weekend, Hijri dates, Eastern Arabic numerals and the `time`
  commands wait for the plugin. The Clock plugin's settings still list the
  bar clock's formats and calendar options while it's on. Your location,
  weather, week start and calendar events stay on the page. A time zone
  or network time change still waiting for your password when you switch
  it off isn't lost: switch it back on while it is still waiting and
  Studio shows it waiting, then its result (one that finished meanwhile
  isn't shown; the card reads the clock afresh). Switched off, its
  settings offer it instead of an empty list, and its details say it
  sets the system clock (asking for your password) and looks up your
  location's time zone online, once: switched off and back on while that
  lookup is on its way, the card waits for its answer instead of asking
  again. Mandara now has 99 built-in plugins. (#335)
- **Keyboard shortcuts is a plugin.** Studio → Keyboard Shortcuts now
  belongs to the Keyboard shortcuts plugin, on by default, and Mandara's
  shortcuts sit in one tidy grouped list. Switching it off never removes
  or stops a shortcut; only the editing waits for the plugin, and an
  edit you hadn't saved is let go at once. A compositor shortcut Save
  or Undo still waiting to write when you switch it off, in Studio or
  from the terminal, now writes nothing of its own, even if you switch it
  straight back on or the running shell is older than the plugin; one
  already writing is published whole or rolled back and can still be
  undone once the plugin is back on. A change a crash or a failed
  rollback left half done is still put back first, and a failure after
  the switch-off still reaches you as a notification. The
  shortcuts cheatsheet stays its own plugin. Mandara now has 100
  built-in plugins. (#336)
- **The window switcher can group your windows by workspace.** Turn on
  "Group by workspace" in Studio → Window Switcher and every window
  sits in a labelled section for its workspace, in order, with the one
  you're on marked and each monitor's name shown when you have several.
  Alt+Tab and the arrow keys still move one window at a time, straight
  through the sections. On MangoWM a window on several tags is listed
  once, under its lowest one, and windows your compositor can't place
  gather under "Other" instead of going missing. Prefer to keep Alt+Tab
  as it is? Bind a key to `mandara msg switcher open --grouped` for the
  grouped view on its own. (#377)

### Improved

- **A smaller Mandara, with the AI agent as an optional companion.** The
  on-device AI Shell Agent now runs in its own program, `mandara-agent`,
  installed beside Mandara only when you want it: open Studio → AI Shell
  Agent and press Install (or run `mandara companion install agent`). It is
  always the same version as Mandara, updates and rolls back with it, and
  the Arch, Debian, Fedora and Nix packages include it. Without it, the
  launcher's `!` row tells you where to install it. Updates, installs and
  rollbacks take turns, a rollback only puts back the agent that came with
  the version it restores, and the update card tells you when the agent
  couldn't follow an update and how to fix it. The installer switches
  Mandara and the agent together and puts Mandara back if the agent can't
  be written, an agent you remove while an update downloads it stays
  removed, and every companion message speaks your language. An update
  that a rollback or another update overtakes says so instead of
  reporting success, an install that something else changed meanwhile
  stops before it touches anything, and uninstalling also removes the
  agent's rollback copy. A rollback never puts back an agent that didn't
  come with the version it restores, and says so instead, and removing the
  agent from a Studio window opened before an update leaves the new
  version's agent alone. An install stopped between putting Mandara and
  the agent in place is undone by the next install or uninstall, so the
  two always match. The agent always lives right beside the `mandara`
  it belongs to, so Mandara, Studio and the terminal always agree on which
  agent that is, and nothing outside Mandara's own folder can stand in for
  it. A Mandara still running after an update or rollback refuses an agent
  of another version and asks for a restart. An update offer shown before
  another update finished never replaces the newer Mandara, and an update
  keeps its rollback copy before it switches, so one stopped after
  switching still rolls back to exactly the version it replaced (and one
  stopped before changed nothing), and installing the agent first settles
  an update that stopped halfway, so its rollback copy is never lost. Reinstalling an
  agent you can't run fixes it, even one another account owns, and
  removing the agent can't leave a copy a rollback would bring back. An
  agent left behind on another version shows in Studio as needing an
  update before use, and the docs say to reopen Studio first to fix it. Installing a local build
  checks that the agent built beside it answers for that version before
  anything is replaced, so an older agent never replaces a working one,
  and running the install from the very Mandara a stopped install left in
  place still installs that Mandara. An install that can't clean up after
  itself keeps what the next one needs to undo it, one that can't be
  undone says why, an agent that is a link is recognized and kept as a
  link, and a Mandara that is a link to another folder no longer blocks an
  install that replaces it. Undoing a stopped first install no longer
  loses the agent it was bringing, never removes a file that took a saved
  copy's place, and never waits on a pipe beside the binary; saved copies
  reach the disk before anything is switched, and an update's agent step
  settles a stopped update first, so an earlier rollback copy is never
  mistaken for the update's own. An install or update whose folder can't
  be saved to disk for certain says so and keeps what the next one needs
  to settle it (an update still brings the agent along), the agent's rollback copy is saved before the new agent
  goes in, nothing an install or update reads waits on a pipe, a folder
  where the agent should be (or a link to nowhere) is reported instead of
  passing silently, an agent that went in but whose folder couldn't be
  saved to disk is reported as installed, not as kept, and the install
  tells you how to bring back an agent it had to undo, or how to install
  the shell alone beside an agent from another build, with that Mandara's
  own path, quoted so a folder with spaces works. Every command it tells
  you to run to fix the agent names the Mandara it belongs to in the same
  way, an update that couldn't bring the agent along no longer guesses
  which version is left, and a rollback to a version from before the
  agent says the agent stays unused until the next update instead of
  suggesting a command that version doesn't have. Uninstalling waits for
  an install or update in progress before it quits Mandara, a dry run
  quits nothing, and Mandara is never removed while something else is
  writing it. Installing from source installs exactly the build whose
  version it checked, even if another build finishes meanwhile, also on
  systems whose temporary folder can't run programs, and a build that
  doesn't say its version stops the install instead of going in without
  one. The copies it runs from that an install stopped halfway leaves in
  the build folder are cleared by the next install from it (never the
  copies of one running beside it, even one just starting), and the
  commands it suggests keep a checkout folder with spaces in one piece. A
  Mandara folder whose name isn't valid text is still named exactly in
  those commands. (#320)
- **The wallpaper generator and Boot look move into companions too.**
  Pictures and video loops are now made by `mandara-wallgen`, and Boot
  look's detection, theme downloads, your image and every boot change by
  `mandara-boot-look`: each runs only while it works, so its memory ends
  with it. Install them on their Studio pages (Wallpaper → Generator and
  Themes → Boot) or with `mandara companion install wallgen` and
  `mandara companion install boot-look`; packages include them, and
  updates keep them in step. Boot changes still show their plan first and
  ask for your approval; the part that runs as an administrator is now a
  root-owned copy of the Boot look companion. Each companion's `--help`
  is in your language. (#321)
- **Updating keeps every feature you use.** Coming from 0.55 or earlier,
  where the AI Shell Agent, the wallpaper generator and Boot look were
  built in, the new version's first start installs the companions the
  features you use need, quietly and from the same signed release, when
  Mandara installed itself; if that fails, one notification says why and
  offers Install, and a package install is asked to update its package.
  Nothing is downloaded for a feature you don't use (a generator
  schedule left on while its plugin is off counts as unused, since it
  never runs then). Later updates add a
  missing companion a feature you use needs too, download companions
  before Mandara itself is replaced and then put them in place together,
  and every message about a companion sends you to its own Studio page.
  A notice that couldn't be shown is shown at the next start instead of
  being lost, its Install button stays after its popup times out and
  still works after Mandara restarts, the Install button answers only
  Mandara's own notification and only installs a companion a feature you
  use still needs, and the
  half-written companion files an update cut off by a crash or power cut
  leaves are tidied away by the next update or start. (#321)
- **Companions clean up after themselves.** When a picture, a video loop
  or a theme download is cancelled, runs out of time or fails, the
  companion and everything it started stop at once, and its half-written
  files are removed. A companion stops with Studio or the shell too, and
  the next run clears the hidden partial files it left; a picture or loop
  stopped in its last moment is kept whole with its recipe, never half
  written, and a new picture never takes the name of one already there.
  Studio's Boot galleries draw at most
  two theme pictures at a time and stop the ones you no longer need, a
  second boot change is refused while the first still runs, and when a
  companion fails, the message now says why in its own words, in your
  language. If Mandara stops waiting for a boot change you approved, it
  says the change is still finishing instead of reporting a failure:
  Studio keeps following it and shows its result, and `mandara msg boot
  status` lists recent changes and how they ended. One you never approved
  is withdrawn, and nothing changes. A preview, size estimate or
  thumbnail that failed can be tried again with Try again (until then the
  last good preview stays marked out of date), and changing an option
  while your image is drawn now draws that image again. Boot theme
  folders are replaced whole or not at all, a stage left half replaced
  is finished before anything reads it, `boot status` still lists your
  backups and changes when detection fails, and paths in any encoding
  reach Studio intact. (#321)
- **Studio from the keyboard.** Tab now reaches the switches, choices,
  buttons, sliders and section headers on Studio's settings pages, right
  from when Studio opens, with a ring showing where you are and the page
  scrolling to keep it in view: Space or Enter flips a switch, presses a
  button or opens a section, and the arrow keys, Page Up/Down, Home and
  End move a slider. While a dialog is open, Tab moves between its
  buttons (Boot's review, removing an app, the Users dialogs, the Stash
  edge question, which Escape answers with "Keep the catcher"), showing
  the ring there too, and stays out of the page behind it. Screen readers
  hear the name of each switch. A slider whose range starts between its steps, such as
  Lyrics rows (3 to 9), now reaches every value by keyboard or by
  dragging, and Home and End go right to its ends, even when the end
  isn't a whole number of steps away. Searching for a setting of a plugin that's off now
  says nothing matches instead of showing an empty page. (#328)
- **A switched-off plugin's settings offer it back.** While a plugin is
  off or removed, the settings it gates leave its settings in Studio →
  Plugins, and its count no longer includes them: the settings offer
  Turn on (or Restore) above anything that still applies, instead of rows
  that change nothing or an empty list. This covers Compositor, Privacy
  center, Window switcher, Typography, App templates, Motion, Date, time
  & location, Wallhaven, Cursor themes and Sound themes. (#335)
- **App templates come with Mandara.** The community and official app
  templates in Studio → Templates now ship inside Mandara, compressed, so
  the catalog opens instantly, works offline and never contacts another
  server. Each release carries the newest templates, with their sources
  and licences noted. Templates you already enabled keep working as
  installed. Nothing is approved for you: the first time you update one
  from the built-in catalog, it asks for a fresh review. Catalogs you
  added yourself keep downloading as before, and so does a catalog you
  pinned to another commit or pointed at another address. Your config
  file keeps the two built-in catalogs in the form older versions read,
  so going back to one keeps your catalogs, enabled templates and
  approvals. Only templates that can be installed are listed, and
  cancelling an install leaves the previous one in place. (#337)
- **Tidier, lighter template cards.** Every card in Studio → Templates is
  now the same height, with long names and app lists ending in an
  ellipsis, so the rows line up. Only the cards on screen are drawn, so
  the catalog scrolls smoothly and Studio stays small. Leaving the page,
  or switching App templates off, lets go of the whole catalog. Tab walks
  through every card, scrolling each one into view, and a card keeps its
  focus while you scroll away. The project cards in Studio → Universe
  work the same way, and Tab now reaches their buttons too. (#341)
- **A lighter shell and Studio.** The window switcher no longer copies
  every window preview each time it draws. Leaving Studio → Compositor,
  hiding Studio or switching the Compositor plugin off now lets go of the
  window list, outputs, drop-in preview and Config doctor reports at once;
  coming back shows the same tab and tag. Studio → GPUI Universe hands
  back its pictures, catalog and their storage the moment you leave, and
  its picture cache on disk now keeps at most 384 MiB, room for the whole
  catalog, dropping the pictures used longest ago. Fonts load only the weights and styles on
  screen instead of every face of a family, so fewer font files are read
  into memory. The main menu draws its wallpaper and cover from small
  copies made at the size shown, and lets go of them when it closes,
  instead of keeping the full-size pictures; and Wallpaper depth builds
  its cut-out without a second screen-sized copy of your wallpaper. Tray
  icons, the media player's app icon and Resources' top apps are decoded
  at the size they're drawn. Chinese and Japanese punctuation (、，。) now
  comes straight from your CJK font: before, finding a font for it read
  more than 150 font files into memory, where now about ten are opened.
  Notification app icons are drawn from a copy at their size instead of
  one twice the icon's own canvas, and a plugin picture that changes,
  such as an album cover, lets go of the one it replaced, as does a
  window that closes, such as a floating panel docked again. A custom
  keyboard layout label is worked out once per layout, in the
  background, instead of reading the system's list of layouts into the
  shell for good; the Sound panel stops copying its app rows on every
  frame; a dock stack's photo previews decode three at a time and stay
  gone once the stack closes; and Studio lets go of the system font list
  once it has drawn your avatar presets. Studio also hands memory freed
  after you leave a page back to the system on the shell's schedule, so
  GPUI Universe leaves about 1 MiB behind instead of about 4. (#323)

### Fixed

- **MangoWM overview settings now change the overview you actually
  open.** MangoWM has two overviews: the classic one, which its hot area
  and `toggleoverview` open, and the workspace overview. Studio's gap,
  scroll and dimming settings only ever reached the workspace overview,
  so changing them left the classic one untouched. Studio → Compositor →
  MangoWM now also has **Overview card gap** and **Overview edge gap** for
  the classic overview, both checked by MangoWM itself before they are
  written. (#324)
- **The Slices and Carousel wallpaper pickers click and frame what you
  see.** A click on a slanted slice picks the slice drawn there, not one
  whose box only reaches under it, and a click picks a wallpaper only when
  you press and release on that same wallpaper, even if typing changed the
  list in between. End, Home and Page keys glide over the last few
  wallpapers instead of showing an empty screen on the way, slices keep the
  framing of the wallpaper whatever their size, and on a small screen at a
  large size the Carousel's side cards are no longer bigger than the
  focused one and its controls stay on screen. In every picker layout a
  right-click on a wallpaper no longer closes the picker, letting go of the
  mouse over the controls never applies the wallpaper behind them, and a
  card keeps its placeholder until its picture has loaded. A picture that
  could not be saved, for example because the disk was full, is tried again
  a few times, then again a minute later or when you reopen the picker,
  even while you leave the picker alone, instead of staying blank until
  Mandara restarts. The cache cleanup no longer removes pictures that are
  still being saved, however long saving one pauses, which made them late.
  A cached thumbnail that is damaged is made again from the wallpaper
  instead of leaving its card blank, also when two pictures repair it at
  once, and it shows again wherever it was drawn. A press beside Arc's
  cards as the picker opens closes it instead of landing on a card not
  shown yet, and a Wallhaven download that
  finishes late never changes which wallpaper a click on the Arc preview
  applies. A slice keeps the same
  brightness while its sharper picture fades in, also as the picker opens
  and closes. A wallpaper whose file name holds a line break is named on
  one line, so a click on its name never closes the picker. A cache
  cleanup only reloads the pictures it removed, a long jump in Slices
  makes the large picture it heads for after the slices on screen, a
  slice gliding into place picks where its picture is drawn, and a click
  on Carousel cards that overlap picks the one in front, or the one behind
  where it shows through a rounded corner. A picture just saved is never
  removed by its own cache cleanup, even with the clock set back. A press
  in a Carousel card's rounded corner, or in the corner of Arc's preview,
  reaches the card behind it or closes the picker instead of being lost or
  applying the wallpaper, and the pointer shows a hand only where a click
  picks. A video that isn't converted yet shows its first frame in Slices
  and Arc too, sharp at every size, also when its thumbnail is made again, and
  a repaired thumbnail of a picture with transparency matches the one
  first made. (#325)
- **Turned text draws in full and in the right order.** Text turned into
  view from just outside its box, also in a tall line, is no longer cut
  away, and it sits in the right place between what is drawn before and
  after it, pictures included. (#325)
- **Removed plugins stay removed.** Applying a profile or importing
  settings no longer removes a plugin, brings back one you removed or
  forgets where it sat, even when the import finishes after you removed
  it. A removed plugin also stays off the bar when the new layout shows
  it, and Restore puts it back where you had it. A plugin you restore or
  move while an import is still running ends up where the imported
  settings put it, as when you import afterwards. A plugin the imported
  settings had removed but you still use keeps a place too. (#329)
- **Only bar plugins in the bar designer.** Studio's bar designer no
  longer offers plugins that have nothing to show in a bar, such as
  Profiles & backups, Privacy center, Window switcher, Boot look, Sound
  themes, GPUI Universe, Performance, Maintenance, Typography, Motion,
  App templates, Date, time & location and Keyboard shortcuts. (#329,
  #330, #331, #332, #333, #334, #335, #336)
- **Window mode starts with nothing picked.** Switching a fresh region
  capture to Window mode could quietly include the window you had focused
  (often your editor), because the region it remembered from your last
  capture matched that window exactly. Window mode now starts empty:
  hovering previews only the window under the pointer, and a window is
  included only when you click it. `screenshot window` with editing after
  still starts on the focused window. Thanks to @ZeLzzzz for the report.
  (#360)
- **Screenshots work when the compositor offers only 24-bit frames.** On
  some setups, such as MangoWM with the proprietary NVIDIA driver, every
  screenshot failed with "invalid capture dimensions" because the screen
  arrived in a 24-bit format Mandara didn't read. Screenshots, the color
  picker, panel captures, window previews and screen recordings now read
  24-bit frames with the right colors, still prefer a 32-bit frame when
  one is offered, and name the format when a compositor offers one Mandara
  can't read. Thanks to @kayshan1 for the diagnosis and the fix it was
  built on. (#368)

### Under the hood

- **Companion tests need nothing but Rust.** The tests that start pretend
  companions and catalog helpers now run Mandara's own test program in a
  fixture mode instead of writing shell scripts. (#320)
- **Steadier toggle tests.** The checks on the new toggle and check box
  corners now pass the corner setting in themselves, so tests that change
  that setting at the same time can no longer make them fail now and
  then. (#326)
- `cargo xtask templates sync` snapshots the template catalogs into a
  reproducible bundle (`--check` reports whether they moved, `--pinned`
  rebuilds the recorded commits). Every shell release refreshes it in the
  release commit, and the snapshot alone never starts a release; a
  template that can't be bundled (a file too large included) is left out
  with a warning, along with its entry in the official list, while a
  preview picture too large to bundle costs only itself; if GitHub can't
  be reached or the catalog can't be built, the last snapshot ships.
  Screenshots are left out by the same rule the installer uses. The
  snapshot is read back with Mandara's own template reader and
  decompressor before it's kept, and `--check` reads the official list
  too, so a release never ships a catalog Mandara would refuse. A write
  that fails halfway puts the previous files back, and fails the release
  if it can't. Tests check templates on fixtures of their own, so a
  refreshed snapshot never fails the release's tests. (#337)

## 0.55.0 — 2026-12-18

skwir, a fast file manager, now installs with Mandara as your Files app and
stays up to date from Studio → About.

### New

- **skwir is your Files app.** `mandara install` now sets up skwir, a fast
  file manager, from its latest release, checked against its published
  checksums, and Studio → About keeps it up to date alongside Mandara.
  Already have skwir, or installed Mandara with a package manager? Then
  Mandara uses what you have and leaves updates to your package manager.
  Don't want it? Skip it with `--no-skwir` or switch it off in Studio →
  About. For #398.

## 0.54.0 — 2026-12-18

Plugins can offer theme switchers, bar tuners, whole Studio pages and
pictures from the web, each behind a permission you grant. Montaza Pier
and Antoniadis Garden bring a twentieth bar preset and Look, MP4 and VP9
clips work as video wallpapers, signing in and out no longer flashes the
text console, and settings from a newer Mandara no longer get in the way
after going back a version.

### New

- **More for plugin authors.** A plugin can ask to read and change chosen
  appearance settings (such as "Read and change Bars › Height"), and the
  change shows at once, like moving a slider in Studio. It reaches
  appearance only: never apps, commands, files, web addresses, plugins,
  shortcuts or security settings, nor look-alikes that download, capture
  your screen or sound, or undo your accessibility choices. Values stay
  inside what Studio's own sliders offer, nothing a plugin sets can fade
  notifications or panels out of sight, a bar setting changes every bar,
  and one click can change several settings together, all or none.
  Changing one needs a click in the plugin. A change to a group of
  settings touches only the ones it names, a plugin can't pick a theme you
  don't have or a colour that isn't one, moving the desktop clock moves
  its widget, and while your fonts are shared with your other apps a
  plugin can change only the shell's own. A plugin's change can't reach
  past its own settings either: it can't move your windows' gaps while
  they follow the bar, or start fetching the weather by showing the
  desktop clock. Only a click or key press in the plugin, or choosing it
  in the launcher, counts as your go-ahead: a plugin command a shortcut, a
  hook or a script runs doesn't. With Studio open on its own, the shell
  checks the plugin's permission again before anything changes and tells
  the plugin what really happened (or that a change may still land, when
  the shell answers too late); with no shell running, Studio saves a
  plugin's change only if the permission is still granted in your saved
  settings too. Plugins can also add up to
  two whole pages to Studio, listed under Extend while they are on with
  the plugin's name beside them and in the page's header ("Moon Phase ›
  Sky"), and never under the name of one of Studio's own pages; the
  keyboard's page-to-page keys reach them too, they refresh on their own
  (at most four times a second in Studio, while the plugin's shell
  surfaces keep its own rate), and the launcher finds a page as soon as
  its plugin is updated. They can load pictures from any public
  website once you allow it. Downloads may be larger (text up to 1 MiB,
  files up to 2 MiB, pictures up to 4 MiB), and the picture cache keeps the
  ones used most recently. Every plugin that already works keeps working.
  (#322)

- **Montaza Pier, a twentieth bar preset.** Studio → Bars → Bar now offers
  a bar that touches no edge at all: a rounded slab floating below the top
  of the screen and clear of both sides, on a soft shadow, its items on
  fine outlined chips and its icons on round outlined buttons. Panels
  still pour out of it. Pick it in Studio or with
  `mandara msg bar style montaza-pier`; any other preset, a Look or
  `bar style none` puts your bar back on its edge with your own side gap.
  A side inset you set while it is on, in Studio or by hand, stays yours
  afterwards, even one set back to the pier's own 12 px. Picking or
  leaving the pier from an older copy of your settings works from the
  side inset your bar has when the change lands, so it never puts back
  an inset you already changed, and leaving it from a copy where the
  inset was already yours still gives back the inset a pier picked
  again since was keeping. Two cases still count as the pier's: an
  inset you change in the file and put back to 12 px before Mandara reads
  it again, and, from an older copy, an inset you set to the very one the
  pier saved in the same change that leaves the pier (an inset set since
  wins). A Look of yours that uses the pier gives back the side gap of
  the bar it lands on, not the one its author had (#338).

- **Antoniadis Garden, a twentieth Look.** Studio → Themes and
  `mandara msg look apply antoniadis-garden` bring an olive garden in
  daylight, named after Alexandria's Antoniadis Garden: the Montaza Pier bar
  floating clear of every edge, a giant day numeral with the month across
  it in the serif Amiri face (Studio → Maintenance downloads it), the music
  card, Material You controls, the slow Felucca drift motion, the Grid
  launcher and notifications at the top centre. It is as much at home in
  dark mode as in light (#339).

### Improved

- **MP4 and VP9 video wallpapers.** Choose an MP4, MOV or M4V, or a WebM
  in VP9, VP8 or H.264, and Mandara converts it once to AV1 in the
  background with your system's ffmpeg, then plays it. Your current
  wallpaper stays until it's ready; the picker shows the progress and a
  notification says when it's done. `mandara install` now offers ffmpeg as
  an optional package. (#371)

### Fixed

- **Your saved Looks that change the bar open again.** A Look you saved
  or imported that changed anything on the bar (its position, its
  outline, the pier) failed to load and was left out of Studio's list.
  It loads now (#338).

- **Desktop widgets keep the font you chose at every weight.** A font that
  ships only a few weights (Amiri, Bangers) used for desktop widgets or the
  lock screen no longer turns into a different font where the text is
  heavier or lighter than those weights, such as a clock's big numerals:
  it now uses its own nearest weight (#339).
Going back to an older Mandara, or updating while the shell runs, no
longer costs you settings.

- **Settings from a newer Mandara no longer get in the way.** After going
  back to an older version, or while a freshly updated Studio talks to a
  shell that hasn't restarted yet, a choice the older version doesn't know
  (a new layout, design, look or bar preset) now affects only that one
  setting. Every other change still applies, saves keep working, and the
  newer value stays in your config file, along with any settings the older
  version doesn't recognise, so updating again brings it back. Studio tells
  you when the running shell couldn't apply something yet and offers to
  restart it, and the shell names such a setting once instead of on every
  start. A setting inside a list whose entries share an id or name can't be
  told apart from its neighbours: it is kept only until you change that
  list, and the copy Mandara keeps beside the config still has it. An idle
  behaviour or event hook with a value this version can't read is left out
  rather than run with a default, an unreadable switch for all event hooks
  keeps them off, and a change to an idle behaviour or hook that the
  running shell can only partly read isn't applied at all. The log names
  such a setting without its value. (#364)
Mandara's builds and releases no longer depend on Docker Hub letting
GitHub's runners pull images, and checks on pull requests finish sooner.

- **Video wallpapers that didn't play now say why.** Setting a video
  Mandara couldn't play used to leave the old wallpaper, or a blank grey
  desktop after a restart, with no message. Now the picker, Studio and
  `mandara msg wallpaper set` explain what's wrong and how to fix it (for
  example, installing ffmpeg), and a wallpaper the desktop can't show is
  reported once with a notification. (#371)

- **Clips your ffmpeg can't read say what to install.** Some systems'
  ffmpeg leaves out H.264 and HEVC (Fedora's ffmpeg-free, for one), so
  converting a phone clip failed with ffmpeg's own error. Mandara now says
  to install the full ffmpeg, with the command for RPM Fusion's on Fedora.
Signing in, signing out, restarting and shutting down stay smooth and
quiet: no more text console between screens, and updates keep the login
screen current.

- **Signing in and out no longer flashes the text console.** Between Mandara
  Login and your desktop, and when you sign out, restart or shut down, the
  screen now fades to the login screen's own colour instead of showing
  terminal text or a blinking cursor, on MangoWM, Niri, Hyprland, Umbriel
  and every other compositor.

- **Updates now keep the login screen current.** Update now in Studio, like
  `mandara update apply`, brings Mandara Login up to the new version too
  (with one password prompt). If that didn't happen, Studio → Login & Lock
  Screens → Login shows **Update login screen**.

### Under the hood

- **Plugin pictures decode within a fixed memory budget.** A plugin's
  pictures now ask the decoder itself to refuse anything that would need
  more than the largest picture Mandara shows, colour profile included,
  instead of relying on the size a file claims. A plugin's web request
  gives up on a name lookup that hangs within its usual 10 seconds (and one
  plugin's stalled lookups can't hold up the others), and a plugin waiting
  on many large replies now gets an answer for each one rather than
  silence. (#322)
A twentieth bar preset: Montaza Pier floats the bar clear of every edge.
A twentieth bar preset: Montaza Pier floats the bar clear of every edge,
and a Look of yours that changes the bar opens again.
A twentieth bar preset and a twentieth Look: Montaza Pier floats the bar
clear of every edge, and Antoniadis Garden builds an olive desktop on it;
a Look of yours that changes the bar opens again.

- **Builds no longer stall on Docker Hub.** The Alpine and Arch Linux
  containers that build and check Mandara now come from the public mirror
  of Docker's official images, so a busy Docker Hub no longer fails a
  build or a release.

- **Pull request checks finish sooner.** A pull request now builds the Nix
  package against the current stable NixOS only; every push to main, and so
  every release, still builds it against stable, unstable and the previous
  release.
Video wallpapers play from MP4, MOV and VP9 files too, and a wallpaper
Mandara can't show now says so instead of failing quietly.

- The login screen's compositor and your session now log to the journal
  (`journalctl -t mandara-greeter`, `journalctl -t mandara-session`) instead
  of being discarded. A journal that is slow to answer when you sign in no
  longer delays it (that output is dropped instead). Once connected, output
  goes to the journal like any service's, so a journal that stops reading
  later can still hold it up.

- Refreshing the login screen after an update never switches login
  managers, never undoes a switch made meanwhile, and never replaces your
  login compositor's settings; `greeter restore latest` still undoes your
  last switch, not a refresh. To refresh it by hand, run
  `sudo mandara greeter use mandara --apply --refresh-only`.

- A login screen restore that waited for another switch to finish stops
  instead of undoing it, and switching away from Mandara Login reloads
  systemd once its leftover console setting is removed.

## 0.53.1 — 2026-12-16

The network panel joins secured networks: Mandara now asks for Wi-Fi,
VPN and other network passwords itself.

### Fixed

- **Join a Wi-Fi network from the network panel.** Clicking a secured
  network you never used now asks for its password in Mandara's own
  dialog, instead of failing quietly. Mandara answers every password
  NetworkManager needs: Wi-Fi, WPA3, WEP, enterprise (802.1X), VPN and
  mobile broadband, and asks again when a saved password stops working.
  Passwords NetworkManager keeps stay there; ones you chose to keep per
  user go to your keyring, where GNOME's were saved too. Switch it off
  in Studio → Network & Bluetooth → Network passwords.

## 0.53.0 — 2026-12-15

Studio → Compositor is reorganized around an overview of what Mandara
writes for your compositor, stops showing settings that would do nothing,
and is now a plugin you can switch off.

### Improved

- **A clearer Compositor page.** Studio → Compositor opens with an
  overview: the running compositor, whether Mandara writes its drop-in and
  whether your config includes it, with Add include line, Write now and
  Reload compositor right there. Compositors are picked in two rows, those
  Mandara writes for and those that keep their own settings; common window
  rules sit with the rule builder, and one-click looks with the window
  look settings.
- **The Compositor plugin.** Drop-in writing, the Config doctor and
  Studio → Compositor are now the Compositor plugin, on by default. Switch
  it off in Plugins and Mandara stops syncing its drop-in automatically
  and checking your config; workspaces, windows, the overview and
  keyboard shortcuts keep working, and native bindings edited in the
  Compositor tab of Keyboard Shortcuts are still saved to your
  compositor's config (on River, applied to the running River), which can
  also update a drop-in Mandara already wrote. Switched back on, it checks
  your config again and tells you about problems it had kept quiet.

### Fixed

- **The Compositor page no longer says it writes when it doesn't.** With
  "Manage compositor drop-in" off, the page said the drop-in was written
  on every change; it now says nothing is written, and the settings it
  would write are locked with that reason.
- **No settings that do nothing for KWin, Aqueous, labwc, COSMIC and
  DriftWM.** Their tabs showed window look and effects rows, window rules
  and presets that Mandara never writes for them; they now say where
  those settings live.
- **Maintenance stops reporting a missing drop-in where none is
  written.** For compositors that keep their own settings, and while
  management is off, the Compositor drop-in and include checks no longer
  show as broken, and River's check speaks of your init instead of an
  include line.
- **Window rule patterns are checked properly.** A bracket or parenthesis
  inside `[ ]` no longer counts as broken, and mistakes such as `*firefox*`
  or an unclosed `[` are now named, in window rules and notification
  rules alike.
- **The Compositor page reads your config files in the background.**
  Checking whether your config includes Mandara's drop-in no longer runs
  on Studio's interface thread every few seconds.

## 0.52.1 — 2026-12-15

GPUI Universe shows every project's picture and scrolls smoothly, and it
is now a plugin you can switch off.

### Improved

- **GPUI Universe shows every picture.** Pictures no longer stop loading
  after the first few dozen cards: the ones you scrolled past longest ago
  make room for new ones. A screenshot that can't be loaded falls back to
  the project's icon, a download that fails is tried again later, and
  screenshots up to 8 MiB load.
- **GPUI Universe scrolls smoothly.** Studio builds only the cards on
  screen and downloads a few pictures at a time, for the cards you can
  see.
- **GPUI Universe is a plugin.** Studio → GPUI Universe, the launcher's
  `&` search and `universe search|open` now belong to the GPUI Universe
  plugin, on by default. Switch it off in Plugins and Mandara downloads
  nothing from the list; an open launcher follows the switch at once, and
  the plugin's launcher entry opens its Studio page.

## 0.52.0 — 2026-12-15

Light and dark now stay in step with the rest of your desktop, in both
directions.

### New

- **Light and dark match your desktop.** Where your desktop keeps its
  light or dark preference in GNOME's settings (`gsettings`), switching the
  shell between light and dark now sets that preference too, and apps that
  follow it, such as GTK 4, Qt, browsers and Electron apps, switch with it.
  The shell also swaps in the light or dark version of your GTK 3 theme when
  it is installed, and flips the dark-theme switch your GTK settings files
  already have. When the desktop's preference changes
  elsewhere, for example in a settings app or with `gsettings`, the shell
  follows. Apps with their own appearance setting keep it. Turn it off with
  **Studio → Themes → Match the desktop** (`theme.sync_system`).

## 0.51.1 — 2026-12-14

A maintenance release: a test that could fail at random on slower build machines is fixed. Nothing changes in the shell itself.

## 0.51.0 — 2026-12-14

Alt+Tab switches faster and back again reliably, running apps can be arranged in the dock, apps such as Telegram can be pinned again, typing in the Niri or Umbriel overview can open the launcher, and the README is shorter, with fresh desktop and Studio screenshots.

### New

- **Type in the overview.** Turn on Studio → Launcher → Type in the
  overview, and typing while Niri's or Umbriel's own overview is open
  opens the launcher with what you typed. The arrow keys still move
  through the overview, Esc and Enter close it, and your compositor
  shortcuts keep working. Leaving the overview closes that launcher, and
  starting an app from it leaves the overview too. Thanks to @ike-fyi for
  the request (#288).

### Improved

- **Smoother everyday panels.** The Translator's text box is focused when
  its panel opens, Enter translates and Shift+Enter starts a new line.
  Typing anywhere in the clipboard panel searches it, and Down moves from
  the search field to the list. Scrolling over the brightness chip in the
  bar changes the brightness. The clock widget's own settings now include
  whether the bar shows the date, and its time and date formats. Thanks
  to @linuxmobile for the suggestions (#260).

- **Drag running apps into your own order in the dock.** Apps that are
  running but not pinned can now be dragged among themselves, and the
  dock keeps that order until they quit. `mandara msg dock status` lists
  them in the same order. Dropping one on the first running slot no
  longer pins it by accident: the pinned group now ends at the edge of
  the last pinned icon. Thanks to @mqrkin for the proposal (#307).
- **A shorter README.** What sets Mandara apart and Why you'll like it
  are now quick reads, the common questions live in the FAQ, and the bar
  presets gallery stays on the website. The hero shows a greeting clock
  over violet mountain ridges, in dark and light, on the README and the
  website, and Studio's Login & Lock Screens page has a new screenshot.

### Fixed

- **Quick brightness changes on external monitors.** On a desktop whose
  monitors are dimmed over DDC/CI, dragging the brightness slider or
  scrolling the bar chip quickly now always lands on the last level you
  chose, instead of stopping a step or two short. `mandara msg
  brightness` reports an error there when no monitor answers.
- **Alt+Tab switches faster and ping-pongs reliably.** A quick Alt+Tab
  switches as soon as you let go, instead of waiting up to half a second,
  once Mandara has checked that no input method such as fcitx5 or IBus is
  running (the very first switch after login can still take the longer
  wait, and with an input method running it is still needed). The window you pick with Alt held is
  focused right away rather than after the closing animation. Tapping Alt+Tab again straight
  after a switch goes back to the window you came from, instead of
  jumping to a third window or being ignored. A slightly nudged mouse no
  longer takes the selection away from the keyboard. Thanks to @mqrkin
  for the detailed report (#308).
- **Pinning apps whose id ends in `.desktop`.** Telegram Desktop
  (`org.telegram.desktop`) and other apps whose id is `.desktop` after a
  two-part prefix can be kept in the dock again, and "Open at login" uses the right file
  for them. A pin that an earlier version saved cut short is recognised
  automatically, so there is nothing to re-pin. Thanks to @mqrkin for the
  report (#306).

## 0.50.0 — 2026-12-14

The snipping tool now lets you choose which windows to include before
taking a screenshot.

### Improved

- **Pick multiple windows in one screenshot.** Click each window to select
  it or click again to deselect it. Press Enter when ready. Gaps between
  selected windows are transparent in the PNG.

## 0.49.3 — 2026-12-13

GPUI Universe cards now share one height, and the page starts by showing the projects that have a picture.

### Improved

- **README banner refreshed.** The header image uses the current phoenix
  logo, higher-contrast lettering on GitHub's light theme, and the
  eleven-compositor / twenty-one-language facts baked into the artwork.
- **GPUI Universe cards share one height.** Every project card is the same
  height. Names and categories stay on one line, and a longer description
  ends in an ellipsis after three lines, so the grid stays even. The
  repository, issue and website buttons stay at the bottom of the card,
  each on its own row, so two buttons and three buttons both fit and a
  long label shortens instead of spilling out.
- **GPUI Universe starts with projects that have a picture.** The
  **With a picture** filter is on when the page opens. Turn it off to see
  projects that have no screenshot or icon.

### New

- **Search GPUI Universe from the launcher and the command line.** Type a
  project name in the launcher, or `&` first to search only GPUI projects.
  Each result shows the link it opens. `mandara msg universe search` lists
  the same matches with their links, and `mandara msg universe open` opens
  one.

## 0.49.2 — 2026-12-13

App icons that come in only one unusual size now show up.

### Fixed

- **Icons in one unusual size.** Apps whose icon comes in only one
  uncommon size, like DevilutionX or Zed from Flathub (512 × 512 only),
  now show their icon in the launcher, the dock and elsewhere.

## 0.49.1 — 2026-12-13

The shell holds less memory behind a still wallpaper and after text recognition.

### Improved

- A still wallpaper no longer keeps an extra full-screen copy in memory on compositors other than Umbriel.
- Text recognition leaves no thread behind once it has gone idle.

## 0.49.0 — 2026-12-12

Shared GPU memory now shows next to VRAM in the system monitor and Resources.

### Improved

- **Shared GPU memory in the system monitor and Resources.** Both now show
  the memory a GPU borrows from system RAM (GTT) next to VRAM. On an
  integrated graphics chip that is the number that actually moves under load:
  the VRAM carve-out stays small while shared memory grows. In the monitor
  widget it is its own opt-in reading (*Shared memory*), so existing monitors
  look the same.

## 0.48.0 — 2026-12-12

Studio lists contributors and GPUI projects, new installs start with film grain, and Mandara follows DriftWM bookmarks.

### New

- **DriftWM.** Mandara now follows DriftWM over its own socket. The bar
  shows canvas bookmarks by name, switches to one when you click it, and
  can move a window to a bookmark. DriftWM keeps its settings in
  `~/.config/driftwm/config.toml`, so Mandara writes nothing there. Add
  `mandara` to `autostart` in that file to start the shell with DriftWM.
- **Contributors on About.** Studio → About lists the people who have
  contributed to Mandara, with their picture and how many changes they
  made. Automated accounts are left out. The list loads in the background
  and is kept for a few hours so opening About again stays quiet.
- **GPUI Universe.** Studio → GPUI Universe shows the apps and libraries
  collected by awesome-gpui, with their pictures, descriptions and
  categories. Search and category chips narrow the grid. Each card can
  open the project, its website, or a new issue, the same way the Plugins
  store does. The catalog and its pictures load off the interface thread,
  and pictures decode only for cards on screen.

### Improved

- **Film grain on new installs.** New configurations start with the film
  grain Mandara ships now: a light neutral film on Studio, cards, bars,
  the launcher and panels, and a slightly stronger surface-tinted film on
  the dock. Settings you already saved stay as they are.
- **MangoWM's new configs leave out `drag_tile_small`.** A new MangoWM
  user config copied from the system defaults no longer receives that
  rejected setting, including a copy the config doctor had commented out.
  Existing MangoWM configs are not rewritten.

### Fixed

- **About lists line up.** On Studio → About, each row of This installation
  is the same height as a row of Project, and the two lists share one height
  when they sit side by side.
- **Named Hyprland workspaces.** Hyprland workspaces that have a name and
  no number now appear on the bar, and a window stays with its workspace
  when you switch away.
- **Workspace numbers stay complete.** A vertical bar shows the whole
  workspace number, so 12 and 123 stay distinct. Long names, including
  wide letters, stay inside their pill.
- **Renamed Hyprland workspaces.** A named workspace keeps working after
  it is renamed, and a shown special workspace still hides the bar when
  one of its windows is fullscreen.


## 0.47.4 — 2026-12-12

Studio can now change the passwords of systemd-homed users.

### Fixed

- **Passwords of systemd-homed users.** Studio → Users couldn't change the
  password of an account systemd-homed manages. It now can: enter the
  current password too, and your login keyring follows the new one, so it
  still unlocks when you sign in.

## 0.47.3 — 2026-12-11

systemd-homed users now appear on the login screen right after boot, not
only after their first logout.

### Fixed

- **systemd-homed users on the first login after boot.** Until a homed
  user's home is unlocked, the system reports a stand-in shell for them, and
  the login screen left them out of the list. They are now listed from the
  first login, not only after logging out.

## 0.47.2 — 2026-12-11

systemd-homed users can now log in from Mandara's login screen and are
recognised by the lock screen, and GTK 3 apps read Mandara's colours again.

### Fixed

- **systemd-homed users on the login screen.** The greeter now lists every
  account the system knows (local, systemd-homed, directory services), not
  just `/etc/passwd`, so homed users can log in by picking their name
  instead of typing it. Every login design shows them.
- **The lock screen and main menu know homed users.** Their full name and
  home folder (for `~/.face`) now come from the same lookup, so a homed user
  no longer sees only their login name and a monogram.
- **A slow user directory no longer holds up the login screen.** Users are
  looked up in the background; the name field works right away, and when
  the list arrives it does not move your cursor or replace a session you
  already picked or a name you already typed. With no desktop session
  installed, logging in still starts your own login shell, even for a name
  typed by hand.
- **Remembered sessions follow the user you log in as.** Typing a name by
  hand, or switching to Other, now picks that user's last session, unless
  you chose one yourself.
- **GTK 3 apps read Mandara's colours.** Translucent colours in the
  generated GTK stylesheet are written as `rgba()`, which GTK 3 accepts;
  before, every GTK 3 app warned about the stylesheet and ignored those
  colours.

## 0.47.1 — 2026-12-10

Clicking a focused app in the dock now cycles through all of its open windows.

### Fixed

- **Dock focus-cycle visits every window of an app.** Clicking a focused app
  with three or more open windows now cycles through all of them in stable
  window-id order instead of bouncing between the two most recently used
  windows.

## 0.47.0 — 2026-12-08

This release turns the single bar into a set of bars you can arrange yourself,
with a manager in Studio and automatic migration for existing configurations.

### New

- **As many bars as you need.** Studio → Bars now has a bar manager: add a
  bar, name it, put it on any edge, give it its own style, size, widgets,
  displays and auto-hide, reorder it, duplicate it, or switch it off without
  deleting it. Bars on the same edge stack; bars on different edges tile
  without overlapping, and the side bars span between them. The
  first bar is the primary one the launcher and `/bar` settings use, and
  Looks keep changing only that bar. Existing configurations are moved over
  automatically, and `/bar/…` keeps working as an alias for the primary.

### Fixed

- **Multi-bar cleanup and stacking edge cases.** Clearing a style restores
  that bar's items even when another bar still shows them, and keeps plugins
  another bar's layout still needs. Stacked bars clear the launcher, session
  menu, panels and auto-hide travel correctly; badges and workspace buttons
  follow the bar they sit on; `bars add` starts empty; and bar commands
  reject unknown targets instead of reporting success.
- **More multi-bar edge cases.** Style signatures seat on the primary even
  when a secondary already shows the same item; Studio's bar manager no
  longer re-selects a removed row or refuse Duplicate before a row is
  clicked; launcher and Beacon clearance follow the launcher's edge and
  output; panels stay inside the surface with stacked floating bars; icon
  scale updates without rebuilding plugins; and joined notifications stay
  cards when a secondary occupies their edge.
- **Stale bar selection, side clearance and panel morph.** Duplicate falls
  back to the primary after Profiles undo removes the selected bar;
  launchers clear secondary left/right bars even when the primary floats on
  another output; vertical-bar panels morph from their chip instead of an
  offset-shifted origin; and Beacon keyboard tests sample the fixture
  output's bars only.
- **Beacon width, hanging session menus and stacked Morph origins.** Beacon
  shrinks below its usual minimum when side bars leave too little room for
  the search bar and mode buttons; Top/Bottom session docks clear stacked
  side bars; and an attached Morph panel on a stacked bar starts at that
  bar's far edge instead of the screen edge.

## 0.46.1 — 2026-12-04

The VPN switches in the Network panel now work instead of restarting the shell.

### Fixed

- **VPN switches no longer crash the shell.** Flipping a VPN's switch in the
  bar's Network panel restarted Mandara before the VPN was touched, so it
  never connected. The switch now connects or disconnects the VPN and shows
  *Connecting…* on its row straight away.

## 0.46.0 — 2026-12-03

Customize the lock screen with morphing password symbols, bring Steam games and non-MPRIS audio to every visualizer, and fix zero panel close-delay freezes, Esc closing the snipping tool, dock and desktop surfaces across monitor hotplug/DPMS, Arabic font syncing, Stash reliability, and Clipboard memory usage.

### New

- **Audio visualizers follow Steam games and non-MPRIS audio.** Any unmuted
  audio stream playing on a live PipeWire / PulseAudio sink (including Steam
  games and apps that do not expose MPRIS) now activates the desktop audio
  visualizers, clock audio ring, and the Media panel's **Live audio**
  spectrum, and automatically follows the active playback sink even when a
  game sends sound directly to another output device.
- **Morphing password symbols and lock-screen customization.** Typed password
  characters on both the lock screen and the login screen (`mandara-greeter`)
  now default to popping in as distinct shapes before morphing smoothly into dots
  (`lock.password_symbols = "shapes-to-dots"` and `[password].mask = "shapes-to-dots"`,
  with configurable hold time via `lock.password_shape_ms` / `[password].shape_hold_ms`),
  alongside `shapes` and `dots`. Studio → Login & Lock Screens → Lock also adds
  `lock.clock_scale`, `lock.clock_color` (`surface`, `accent`, `gradient`,
  `dim`), `lock.vignette`, `lock.field_style` (`glass`, `solid`, `outlined`,
  `underline`), `lock.field_width`, `lock.avatar_shape` (`circle`, `squircle`,
  `rounded-square`, `scalloped`), custom `lock.greeting` (supporting `{user}`),
  and custom `lock.prompt_text`.

### Fixed

- **Zero panel close delay no longer freezes the shell.** Setting
  `panels.leave_delay_ms = 0` in Studio → Bars → Drop-down panels no longer
  spins the UI thread when the pointer leaves the sidebar or a panel; it yields
  cleanly until the pointer settles outside, and Wayland pointer-leave events
  clear element hover state before firing mouse-exit callbacks. (#274)
- **Esc closes the snipping tool immediately.** Pressing `Esc` (or
  right-clicking) while snipping now closes the screenshot tool by default
  instead of leaving the compact idle toolbar behind, which required a click
  first on Hyprland before `Esc` would close it. The **Pause** button on the
  snipping toolbar still switches to the idle toolbar, and Studio → Plugins →
  Screenshot → *Escape key* (`escape = "toolbar"`) brings back the previous
  behavior. (#275)
- **Dock, desktop cards, floating panels, and Stash shelves recover across monitor power cycles and hotplug.**
  The dock now tracks output changes once fresh Wayland geometry is published,
  reopening missing or re-added monitors after DPMS sleep, suspend, monitor
  hotplug, scale changes, and delayed multi-monitor startup, while updating
  shifted monitor origins in place for smart auto-hide. Desktop widget cards,
  remembered floating panels, and open Stash shelves follow the same output
  updates and refresh cleanly when displays reconnect. (#277)
- **Arabic font selection applies across GPUI, lock screen, and Flatpaks.**
  Changing the Arabic font (such as `Alexandria`) updates GPUI font fallbacks
  and live windows immediately, prefers the configured Arabic font over generic
  system fonts covering Arabic glyphs, applies Arabic-script fontconfig
  rules without overriding scripture fonts (`Amiri`, `Amiri Quran`,
  `Scheherazade New`) or Latin monospace faces, and syncs fontconfig rules for Flatpak apps.
  Font sync now works reliably whether `~/.config/fontconfig` is owned by the
  user or by `root`: failed writes never leave phantom ownership entries or
  block GTK/Qt/KDE syncing, and Studio → Typography offers one-click elevated
  setup/removal (`mandara fonts-admin`) when `root` owns the fontconfig folder
  while keeping `fonts.conf` untouched.
- **Stash edge-triggering, single-shelf reliability, and memory.** Stash now
  triggers only while holding or dragging rather than on bare pointer motion or
  during overview mode, keeps a single shelf window across restores and menu
  actions, serializes shelf state off the UI thread, caches decoded thumbnails
  on disk, and releases transient caches when minimized or closed.

### Improved

- **Lower Clipboard memory usage.** Large copied text entries spill to disk
  rather than staying resident, clipboard thumbnails are pre-scaled once on
  disk and shared with the Launcher instead of warmed eagerly by the bar, pipe
  reads are bounded by the configured MIME size limits, and freed allocations
  are returned promptly after trimming or closing.

## 0.45.0 — 2026-12-01

Connect and disconnect your VPNs right from the bar's Network panel.

### New

- **VPNs in the Network panel.** The bar's Network panel lists your saved
  NetworkManager VPNs (WireGuard, OpenVPN and other plugins) with a switch
  to connect or disconnect each one, without opening Studio. Connecting
  one also makes it the VPN `network vpn up` reconnects. How many are
  listed is Studio → Plugins → Network → *VPNs shown* (4 by default).

## 0.44.3 — 2026-12-01

Desktop Widgets-tab items show again on the software wallpaper, even without a loaded image.

### Fixed

- **Desktop Widgets-tab items show on the software wallpaper.** Studio →
  Desktop → Widgets items could stay invisible on the live desktop while the
  Studio preview looked fine: they were cleared when Mandara was not drawing
  the wallpaper image, they waited on a loaded wallpaper slot, static widget
  planes dropped their shared-memory buffer after the first paint (some
  compositors then blanked the subsurface), and Fetch / Profile / Glance data
  was skipped when the notebook store was not ready. Those paths now paint
  without a wallpaper slot, keep their buffers, and fill widget data
  independently. (#268)

### Improved

- **`diagnostics frames` reports mapped Widgets-tab planes.** The report
  includes `desktop_widgets_mapped` (how many of those items currently have a
  painted plane), so a scene that carries widgets but never lays them out is
  easy to spot next to `desktop_widgets`.

## 0.44.2 — 2026-12-01

Desktop clocks and monitors show again when Mandara draws the wallpaper with GPUI.

### Fixed

- **Desktop widgets show on the GPUI wallpaper.** Studio → Desktop → Widgets
  items (clocks, system monitors and the rest painted on the wallpaper) only
  drew on the software wallpaper canvas. When that canvas was off or had
  fallen back to GPUI (`MANDARA_WALLPAPER_RENDERER=gpui`, or after it failed),
  the Studio preview still showed them and Cards & visualizers still worked,
  but the live desktop stayed empty. The GPUI wallpaper now paints those
  widgets with the same painters. (#268)

### Improved

- **Clearer GitHub issue forms.** New issue opens a chooser for bug, feature,
  improvement, collaboration, documentation, performance, compositor,
  translation and plugin reports, with contact links for security, docs and
  Discord.
- **`diagnostics frames` names the wallpaper renderer.** The report includes
  `wallpaper_renderer` (`software` / `gpui` / `none`) and `desktop_widgets`
  (how many Wallpaper-plane widgets the software scene last carried). A
  software→GPUI fallback also clears the old `desktop_passes` counters, so a
  leftover non-zero count cannot be mistaken for the software path still
  running.

## 0.44.1 — 2026-11-30

Templates uses the same page tabs as the rest of Studio.

### Improved

- **Templates uses the same page tabs as Themes.** Studio → Templates now
  has the underlined tab bar shared with Themes, Desktop and Login & Lock,
  instead of a separate segmented switch.

### Fixed

- **Arrow keys stay on Studio's page tabs.** Moving through Templates (and
  every other underlined tab bar) with the arrows no longer jumps focus into
  an editor; Enter, Space and click still open the tab as before.

## 0.44.0 — 2026-11-30

Software dimming now reaches fullscreen windows, has a wider range, and brightness can live on the bar.

### Improved

- **The software range is three times the hardware floor.** With a 1% floor
  the backlight still stops at 1%, but the slider now fades gradually through
  0–3% instead of only 0–1%. Hardware ramps continuously up to that ceiling,
  so it never jumps when the overlay ends.
- **Brightness can live on the bar.** Add the *Quick settings* plugin to your
  bar items for a sun chip with the current percentage; its sun turns the
  accent colour while dimming is software-based, and clicking it opens the
  sidebar's quick settings.

### Fixed

- **Software dimming now covers fullscreen windows.** While the toggle is on,
  the shell surfaces use the overlay layer, so a fullscreen game or video
  can no longer sit above the dimming tint. (This also puts the bar above
  fullscreen windows, the same as the existing *over fullscreen* option.)
- **Desktop right-click on Niri when a Nix rule matched desktop too.** Mandara's
  Niri drop-in now also sets `place-within-backdrop false` on `mandara-desktop`
  (and the desktop menu / edit surfaces), so a combined
  `mandara-(wallpaper|desktop)` backdrop rule no longer swallows desktop
  clicks. Only the passive `mandara-wallpaper-backdrop` copy stays in the
  Overview backdrop.

## 0.43.0 — 2026-11-29

Updates now bring the login screen along with the shell.

### Improved

- **`mandara update apply` refreshes Mandara Login too.** When the login screen is already in use, the update installs its new binary there as well (asking for authorization once per version), so fixes take effect at the next login without a separate command. Fresh installs already set up Mandara Login as before.

## 0.42.2 — 2026-11-29

The brightness slider now makes its software dimming range visible.

### Improved

- **The brightness slider shows which part is software-based.** With software
  dimming on, the quick-settings slider tints the range below the hardware
  floor, puts a tick at the floor, and says how much of the current dimming
  comes from the overlay — so one slider is still one slider, but its two
  ranges are easy to see.

## 0.42.1 — 2026-11-29

Niri logins no longer print systemd's deprecated `import-environment` warning.
The repository now ships Code of Conduct, Contributing and Security guides.
The shell no longer scans every installed app on the UI thread at startup.

### New

- **Community policy files.** `CODE_OF_CONDUCT.md`, `CONTRIBUTING.md` and
  `SECURITY.md` are in the repository root, with links from the README.

### Fixed

- **Niri login no longer prints the systemd `import-environment` deprecation
  warning.** Mandara Login's session handoff imports the login environment the
  supported way; Niri's own session wrapper is left untouched. Refresh the
  installed greeter to get the fix.
- **Faster shell start on slow disks.** The dock no longer lists every
  `.desktop` file (and resolves each icon) on the UI thread before the bar
  can paint. App discovery runs in the background when the dock is on, and
  the plugin registry is built before the UI event loop starts. When that
  catalog finishes, a window that only then gets its desktop id is not
  treated as recently closed.

## 0.42.0 — 2026-11-29

App templates and the native app switches now have one place in Studio, with
their details and controls together on each card.

### New

- **Templates have their own page in Studio's sidebar.** The app-template catalog opens straight away, without pagination. Clickable category chips narrow the list. A switch at the top moves between the catalog, **Mandara apps**, **Template sources** and **Your templates**, with the editor above the cards. Native app switches moved here from Themes; ordinary theme choices stay there. Each template card keeps its details inline and adds an enable switch that applies immediately. Catalog entries already in Your templates are hidden here.

## 0.41.2 — 2026-11-28

The brightness slider now reaches into a software dimming range below the
hardware floor, and Niri workspace scrolling shows the wallpaper again
instead of a grey backdrop.

### New

- **Software dimming below the hardware brightness floor.** Turn on *Studio →
  Displays → Software dimming* and the one brightness slider keeps working
  past the backlight's lowest step: hardware stays at the floor and a soft
  overlay supplies the rest. It also works on machines with no backlight,
  dims the lock screen, and shows a *Software dimming* note whenever the
  range is overlay-based.

### Improved

- **Task progress tells PR hand-offs apart from user decisions.** A progress
  task labelled `(waiting for PR)` now shows an "Awaiting PR" pill and a
  steady accent light instead of the amber "Waiting" state, so finished work
  waiting to be merged no longer reads as stalled.

### Fixed

- **The console stays dark around login, restart and shutdown.** Mandara's
  login compositor, every Wayland and X11 session, and power actions keep the
  login VT in graphics mode until the graphical display takes over. Refresh
  the installed greeter to get the login part.
- **The user-decision light wins over a pending PR.** The bar chip shows the
  amber waiting light when both kinds of task are on the board.
- **Software dimming stays accurate on machines without usable DDC/CI.** A
  queued external-monitor request no longer counts as working hardware, and
  the backlight's own read-back no longer overwrites the slider's request.
- **The installer compares the compositor greetd actually runs.** A Niri or
  Hyprland login is no longer judged against cage's command.
- **Niri no longer shows a grey gap when scrolling workspaces.** Mandara keeps
  a passive wallpaper copy in Niri's Overview backdrop, so workspace and tile
  navigation show the wallpaper again instead of the default grey — without
  taking desktop right-clicks away from the interactive wallpaper.

## 0.41.1 — 2026-11-28

The progress board keeps active work when it needs to drop a task.

### Fixed

- **A full progress board no longer evicts active work before waiting tasks.**
  When every task is active, a task waiting for the user is trimmed before a
  running one; an all-running board still drops the oldest task.

## 0.41.0 — 2026-11-28

The task progress light redraws with less work each frame.

### Improved

- **Task progress redraws do less work.** The animated bar light reuses its
  size and brightness settings and its gradient fills between frames instead
  of reading and rebuilding them on every frame.
- **Progress tasks can report activity without faking progress.** Scripts and
  agents can call `mandara msg progress touch <id> [label]` to show they are
  still working: the running light keeps animating and elapsed time keeps
  counting, without a stall warning.
- **Progress tasks can say they are waiting for the user.** `mandara msg
  progress wait <id> [label]` holds the light steady amber instead of
  breathing, keeps the value and elapsed time, and never stalls. A later
  `progress touch` resumes the same task.

## 0.40.0 — 2026-11-26

The task progress chip keeps a quiet light in the bar between tasks.

### Improved

- **Task progress light.** The built-in progress chip uses one visual language:
  a soft breathing light while a task runs, a dim row when idle (when
  `show_when_idle` is on), and solid green or red cells for finished and failed
  tasks. Cell size, spacing, breath period and brightness are settings in
  Studio → Plugins → Task progress.

## 0.39.0 — 2026-11-26

On MangoWM, Overview can open the new workspace overview from 0.19.

### Improved

- **MangoWM workspace overview.** Studio → Compositor chooses whether Overview
  (hot corner, bar middle-click, `compositor overview toggle`) opens the classic
  packed-card overview or MangoWM 0.19+'s draggable workspace overview
  (`all` / `occupied` / scrolling). Optional gap, scroll direction and dim
  opacities go into the generated drop-in when set.

## 0.38.9 — 2026-11-26

Third-party plugin views size meters correctly, animated plugins may refresh
faster with full motion, and the task progress bar can show a quiet ring while
idle.

### Fixed

- **Plugin meter width.** Third-party plugin meters honour a set width instead
  of always stretching full width, including widths below the former
  40-pixel minimum. (#248)

### Improved

- **Plugin refresh interval.** `refresh-ms` can go down to 33 ms with full
  motion; reduce motion still floors at 250 ms. (#249)
- **Task progress idle ring.** When nothing is running, the bar can draw a
  quiet ring (`show_when_idle` under `[plugins.settings.progress]`). (#250)

## 0.38.8 — 2026-11-26

The changes in this release, taken from its commit history.

### Changes

- Keep the overview wallpaper at full resolution (#247).

## 0.38.7 — 2026-11-25

Desktop right-click works again on Niri when an older rule still put the
wallpaper in the Overview backdrop, and the cursor no longer flickers when
you cross onto empty desktop.

### Fixed

- **Desktop right-click menu on Niri (again).** Mandara's Niri drop-in now
  sets `place-within-backdrop false` on `mandara-wallpaper`, so it overrides
  an earlier `true` left in a copied drop-in or a Nix config. Backdrop
  layers ignore all pointer input; without the clear, right-click never
  reached the desktop menu even after Mandara stopped writing `true`.
- **Glitchy cursor over the wallpaper.** The software wallpaper canvas only
  sets the default cursor shape when the pointer enters a canvas root, and
  skips a repeat set during the same enter so the sprite is not rebuilt for
  nothing. Leave and destroying the canvas clear the cache so the next enter
  still replaces a text or resize cursor from another client, even when the
  compositor sends no Leave for the old surface.

## 0.38.6 — 2026-11-25

The changes in this release, taken from its commit history.

### Changes

- Show wallpaper on Umbriel overview (#245).

## 0.38.5 — 2026-11-25

The changes in this release, taken from its commit history.

### Changes

- Silence Hyprland start-hyprland watchdog warning (#242).

## 0.38.4 — 2026-11-25

Brightness on amdgpu tracks the real panel level again, and Mandara Login no
longer shows Hyprland's start-hyprland watchdog toast at the greeter.

### Fixed

- **amdgpu brightness steps and percentage.** Mandara reads the panel level
  from sysfs `brightness` (the same linear scale logind writes), not
  `actual_brightness`. On amdgpu that second file is a non-linear panel
  curve that never reaches max, so up/down looked stuck or jumped to the
  floor and full brightness showed about 89%. External changes (including
  `brightnessctl`) still drive the OSD: the watcher keeps polling
  `actual_brightness` for notifications, then re-reads `brightness` for
  the value. The quick-settings and sidebar sliders share this path. (#240)
- **Hyprland login-screen watchdog warning.** The generated Mandara Login
  Hyprland config (`/etc/mandara/greeter-hyprland.lua` or `.conf`) sets
  `misc.disable_watchdog_warning = true`, so boot no longer shows "Hyprland
  was started without start-hyprland" when greetd launches Hyprland directly.
  Re-run `sudo mandara greeter install --compositor hyprland` to refresh an
  existing install. (#241)

## 0.38.3 — 2026-11-25

Desktop right-click works again on Niri, Hyprland shows wallpapers instead of
a black hole, Mandara Login no longer flashes a TTY into the session, and the
launcher can focus a running app instead of starting another one.

### Fixed

- **Desktop right-click menu on Niri.** Mandara no longer puts the wallpaper
  in Niri's Overview backdrop (`place-within-backdrop`). That rule made Niri
  ignore all pointer input on the wallpaper, so the desktop context menu never
  opened on software-canvas and GPUI wallpaper setups alike.
- **Black wallpaper on Hyprland.** The wallpaper layer turns blur off, and on
  Hyprland the canvas root stays an opaque black under the wallpaper planes so
  Hyprland still composites those subsurfaces (a fully transparent root left a
  black hole). Live wallpapers keep a transparent root so the scene shows
  through.
- **TTY flash after Mandara Login.** Wayland sessions start through
  `mandara greeter handoff`, which keeps the login VT in graphics mode, blanks
  it and redirects session stdio away from the console before `exec`ing the
  compositor — so greetd's text-mode reset between greeter and desktop no
  longer flashes a terminal.

### New

- **Launcher: focus a running app.** Studio → Launcher → Starting apps →
  **Already-open apps** (`[launcher.launch] running_apps = "focus"`) focuses
  the app's most recently used window instead of starting another instance.
  Shift+Enter or Ctrl+Enter still launches; desktop actions always launch.
  Per-app override: `[launcher.overrides.<id>] running = "launch"|"focus"`.
  Matching honours `[apps] id_map`. `mandara msg launcher run --dry-run`
  reports `focus: …` when it would switch. (#238)

## 0.38.2 — 2026-11-23

The changes in this release, taken from its commit history.

### Changes

- Isolate admin setup-and-run test from real install (#237).

## 0.38.1 — 2026-11-23

Plugin desktop widgets refresh when their settings change, and the desktop
right-click menu works when Mandara draws the wallpaper with GPUI.

### Fixed

- **Third-party desktop widgets follow plugin settings.** Changing a value
  under Studio → Plugins or with `mandara msg config set /plugins/settings/…`
  updates that plugin's desktop widget at once (no `plugins reload` and no
  short `refresh-ms` poll). (#234)
- **Desktop right-click on the GPUI wallpaper.** When the software wallpaper
  canvas is off or unavailable (`MANDARA_WALLPAPER_RENDERER=gpui`, or a
  fallback after the canvas fails), the GPUI wallpaper layer takes
  right-clicks again and opens the desktop context menu (ring or list),
  including hold-to-drag on the ring. That restores the menu on setups such
  as some NixOS / Niri sessions where only the GPUI wallpaper was running.

## 0.38.0 — 2026-11-23

Apple-grade dock polish: freestanding icons, snappier springs, and live Studio / `mandara msg` knobs.

### Improved

- **Dock icons stand on their own.** Freestanding app icons (no per-icon
  plate or soft halo), a larger default size (56 px), snappier spring feel
  presets (Crisp / Fluid / Taut / Off), optional auto-squircle baking into a
  disk-cached 128×128 atlas, and click behaviour (focus/cycle or
  minimize/restore). Studio → Dock and `mandara msg dock status` expose the
  new settings live.

### Fixed

- **Dock clicks and icon baking.** Focus/cycle advances past the focused
  window (and wraps), minimize/restore acts on every open window of the app,
  icon atlas work stays off the UI thread with a shared in-process cache, and
  the dock's input mask only keeps tooltip headroom while something is
  hovered.
- **Dock auto-squircle cache writes.** Atlas tiles encode as PNG correctly
  (temp files no longer lose their format), idle docks wake when a bake
  finishes, and paints no longer stat the cache on the UI thread.

## 0.37.1 — 2026-11-22

Default fonts and opt-in system font sync, plus robustness and performance fixes across the shell, greeter, Studio, compositor drivers and vendored GPUI (Wayland buffer scale, lock screen, config safety, services, idle wake-ups, memory).

### New

- **Default fonts match Studio's Families.** New installs use *Inter*,
  *Alexandria* (UI display and Arabic) and *CaskaydiaCove Nerd Font Mono*.
  When that Nerd Font is missing, the shell substitutes another installed
  Nerd Font mono (or Cascadia / JetBrains Mono). Studio → Maintenance →
  Mandara fonts warns and can Download / install CaskaydiaCove from the
  official Nerd Fonts archive into `~/.local/share/fonts/mandara`, then
  refreshes the font cache.

- **System font sync (opt-in).** Studio → Typography → System fonts can push
  Mandara's interface and monospace faces to fontconfig (and browsers that
  follow it), GTK, Qt and KDE, with a master switch and per-target toggles.
  Off by default; turning a target off restores what Mandara changed.

### Fixed

- Batch-integration review follow-ups: Studio sees monitors again without the
  shell's overlay map; dim overlays clear after an unplug; `sudo mandara
  greeter apply-config` accepts public root-owned drafts; a system CaskaydiaCove
  counts as installed; Qt font sync writes a quoted INI string; audio reconnects
  as soon as Pulse is back; turning clipboard persistence off deletes the file
  immediately; font-sync ownership survives unreadable records; polkit, sleep
  inhibitors, tray registration and notification expiry handle the edge cases
  CodeRabbit flagged on the review stages. Boot-theme and marketplace installs
  keep previous versions when a rollback fails; install temp dirs are 0700;
  GRUB menus publish beside their resolved target; confined tree copies check
  ownership on every file; FreeBSD builds gate Linux `openat2`; wallpaper size
  tests match the pixel budget.

- **The bar no longer vanishes for good on Umbriel and other wlroots
  compositors.** A window with a half-pixel size at a 2× buffer scale made
  the compositor drop Mandara's connection, taking the bar, wallpaper and
  lock screen with it. Sizes are now whole pixels, and if the connection is
  ever lost the shell exits so its supervisor restarts it, instead of
  spinning at full CPU and flooding the journal.

- Log lines no longer flash on the login screen's console between signing in
  and the desktop appearing. When Mandara runs on a text console its logs go
  to the journal instead (`journalctl -t mandara`), and the console is
  cleared once the session starts. Terminals and pipes still get logs on
  stderr.

- A tray app, Bluetooth device or sound server that stops answering no longer
  freezes the tray, the Bluetooth panel or the volume controls: every call has
  a time limit, and lost connections (Bluetooth agent, polkit agent, sleep and
  lock watchers, audio, privacy indicators, clipboard history) reconnect with
  growing delays instead of staying dead or retrying in a tight loop.

- Bluetooth pairing prompts for PIN or passkey display update in place, only
  an explicit *Accept* confirms a pairing, and the agent re-registers itself
  when BlueZ restarts. The same goes for the polkit password prompt.

- Opening a link or a drive no longer blocks the shell, and a lock request
  with no lock screen listening reports an error instead of doing nothing.

- Notification images and the clipboard history are stored private to you,
  written less often, and old notification images are cleaned up.

- Notifications that expire on their own are now reported as expired to the
  app that sent them.

- Mandara idles quieter: the power and sleep watchers no longer spin or poll,
  Bluetooth no longer rebuilds its state on every scan result, and the
  notification housekeeper sleeps until it has something to do.

- Playing audio in the background no longer stops the screen from locking: with *Stay awake while media plays* on, media holds back turning the screens off and sleeping, but the session still locks.

- A notification that replaces another one (volume, brightness, progress, now playing) stays for its full time instead of vanishing early.

- The fade overlay no longer stays up on compositors that cannot turn screens off, and a fade is cancelled when something starts holding the idle stages back.

- If the idle watcher cannot connect to the compositor, it retries with a growing delay instead of reconnecting on every shell update.

- Links in notes, feeds and clipboard previews open only for `http`, `https` and `mailto` addresses, and opening one no longer freezes the shell while the desktop portal answers. Files with `#`, `?`, `%` or spaces in their name open from the launcher.

- A video wallpaper whose decoder failed once tries again after 30 seconds instead of staying on its poster until you change it. Notification icons that point at a file that is written a moment later now show up. Calendar reloads that overlap no longer let an older result overwrite a newer one. Files dropped on a stash shelf are readable only by you.

- A plugin that answers every reply with a new request is slowed down instead of waking the shell 125 times a second.

- **A frozen shell restarts by itself.** When Mandara is started by its supervisor (the plain `mandara` command, which is what your session runs), it now checks every few seconds that the shell's interface still answers. A shell that spins at full CPU or deadlocks is killed after about 30 seconds and restarted like after a crash, instead of leaving you with a dead bar. Turning off *Restart automatically after a crash* in Studio → General leaves a frozen shell alone.

- Stopping the supervisor (log out, `systemctl stop`, Ctrl-C) no longer hangs on a shell that ignores `SIGTERM`: it is killed after 8 seconds. A stop that arrives while the supervisor is waiting to restart a crashed shell now ends it right away instead of starting one more shell first, and a shell that asks for a restart on every start is slowed down instead of respawning in a tight loop.

- A stuck shell can no longer pile up threads from `mandara msg` or Studio: the control socket serves at most 32 requests at once, refuses oversized or too-slow requests, answers "too busy" or "did not answer in time" instead of waiting forever, and is only accessible to you.

- A second `mandara studio` now brings the open Studio forward even when another client is stuck on its socket, and two Studios started together no longer race for it.

- The idle shell no longer wakes up every 30 seconds to compact its memory unless something freed a meaningful amount of it.

- A wallpaper file name or a community theme name can no longer smuggle extra lines into the app themes Mandara writes (kitty, Neovim, GTK, Qt, Kvantum, Firefox, Vesktop and the rest): line breaks and comment endings in the name are neutralised, so a downloaded wallpaper cannot make another app run code.

- App themes keep a config file's Windows (CRLF) line endings instead of rewriting the whole file on every theme change, and backups of your configs are never written through a symlink someone placed at the backup path.

- Light-only themes no longer get dark-mode OLED black applied when the shell asks for a dark palette, and theme lookups (login screen, menus) re-read your theme folder only when its files change, so they cost far less.

- A wallpaper that crashes the image decoder no longer leaves later theme changes waiting for it, and the message for an interrupted theme write whose backup is gone now names the files involved and how to continue.

- If Mandara is killed in the middle of a two-file shortcut change, the next shortcut edit puts the half-written files back from their recovery copies instead of leaving a mismatched pair.

- **One odd event no longer stalls the bar.** A malformed event or error line from niri or Umbriel is skipped and logged once instead of dropping the connection and reconnecting in a loop. If your Umbriel does not know one of the event families Mandara asks for, Mandara stops asking for it and follows the rest.

- **A stuck compositor command no longer hangs Mandara.** River commands and `umbriel msg` fallbacks give up after two seconds, River's connection setup is bounded the same way, and oversized or endless replies are cut off.

- **niri actions with arguments that are not JSON now say so** instead of silently running with no arguments.

- Dropping something onto a Stash shelf, or dragging one out, can no longer disconnect the whole shell when the other program offers only a move: the drop is just refused. Dragging out to a program that only copies leaves the items on the shelf, even with *Move items out* on, since nothing was moved.

- Dragging a large picture or long text out of a shelf no longer freezes the shell while the other program reads it, and pasting while the compositor is busy no longer crashes it.

- A window whose drawing keeps failing (an output that is switched off, a lost compositor connection) now retries more and more slowly, down to once a second, instead of sixty times a second with an error each time; the shell also shuts down cleanly after a lost connection.

- After a GPU reset the shell keeps answering the compositor while it waits for the GPU to come back, trying again every few seconds instead of freezing for a third of a second per try.

- Idle wallpaper-transition and path-drawing memory is given back about a second and a half after the last frame that used it, even when nothing else redraws, and a transition no longer gets rebuilt whenever the bar's progress rings change size.

- A wallpaper change effect no longer makes every other drawn shape in a frame take half as much memory again.

- **Studio no longer hangs on a stuck helper.** Administrator actions, update
  jobs, theme downloads and wallpaper jobs give up with a clear error after a
  deadline instead of waiting forever, and a stuck monitor-brightness write no
  longer freezes that monitor's slider.

- **Installing the helper from Studio uses the running program.** The root
  helper is installed from the exact binary that is running, not from a path
  that could be swapped after you approve the prompt.

- **A failed password no longer leaves a half-made account.** Creating a user
  whose password can't be set removes the new account again; typed passwords
  are wiped from memory once used.

- **Boot look and symlinked configs.** A bootloader config that is a symlink
  (for example one kept in a dotfiles repository) stays a symlink through an
  apply and a restore. The staged theme folder must belong to the account that
  asked, and is read without following links. Staging a generated image
  replaces the splash, GRUB theme and Limine wallpaper together or not at all,
  and an unpinned theme download gives up after fifteen minutes.

- **Plugin installs are all or nothing.** A failed or interrupted install or
  update leaves the previous version in place; archives with a huge number of
  files are refused, and a release whose `SHA256SUMS` doesn't list the archive
  is refused.

- **Wallpaper generator and WebP renders are capped at 7680×4320 pixels** in
  total, so a huge custom size can't use several gigabytes of memory; a larger
  custom size is shortened, and `WxH` over the cap is refused on the command
  line.

- **Plugins.** A manifest whose `entry` is an absolute path or contains `..`
  is rejected, and the compiled-plugin cache keeps only the 64 most recently
  used builds.

- **Language packs are read into memory instead of mapped**, so overwriting a
  pack file while Mandara runs can no longer crash it.

- **`install.sh`** accepts plain HTTP only for a real loopback mirror, and
  never builds its work folder from an unset `HOME`.

- **Startup is faster with a wallpaper theme.** The wallpaper's colours are
  worked out in the background and fade in instead of delaying the first
  frame, and a compositor that keeps closing the wallpaper surface is retried
  with growing waits instead of in a tight loop.

- **Plugin folders with spaces or special characters** now open correctly from
  Studio.

- **Switching to Mandara Login is all-or-nothing.** If enabling greetd fails halfway, the display manager you had is enabled again and the files that were written are put back, instead of leaving a machine with no login screen. Going back to your old manager rolls back the same way.

- **The login screen starts faster and no longer freezes.** Profile pictures are decoded in the background (and oversized or odd files are ignored), and Shut down, Restart, Suspend and Hibernate no longer lock the screen while the command runs; a failure shows a message.

- **The login screen rests when idle.** After the idle time it redraws about ten times a second instead of every frame, using far less power until you touch the mouse or keyboard.

- **A stuck login service can't hang the login screen.** A greetd that stops answering ends in an error after two minutes and the next attempt starts on a fresh connection; pressing Escape during sign-in discards the abandoned attempt's late answer; passwords are wiped from more of the buffers they pass through.

- **Installing a login-screen design from Studio is safer.** The root helper only reads a draft you own, never follows a link to a file you can't read, and refuses oversized or special files; the draft is saved atomically, and typing in a text field saves once you pause instead of on every keystroke.

- **The restore-previous-manager record is protected.** It is kept in the root-only backup folder and validated before use.

- **The no-session fallback uses your own login shell** instead of the login screen's.

- **Importing settings can no longer grant plugin permissions.** An imported
  file, a full profile or a hand-made profile now keeps the plugin
  permissions and the on/off state of plugins you already have; permissions
  are only given in Studio → Plugins.

- **A settings file with one bad value no longer resets everything.** Mandara
  keeps every value it can read, puts the others back to their defaults, tells
  you which ones, and keeps your original file next to it
  (`config.toml.invalid-…`). Settings a newer version added are kept when an
  older one saves.

- **A settings change that can't be saved is no longer lost silently.** Mandara
  retries, and if it still fails it shows a notification that opens Studio.

- **Import, profiles and backups are safer.** Studio no longer freezes while
  importing a settings file or writing the support report; two profiles whose
  names look alike (“Work” and “work!”) can't overwrite or delete each other;
  backups follow symlinked dotfiles, skip regenerated files and keep only the
  last 20; Maintenance repair, restore and factory reset check the file the
  way the shell does and write it under the same lock as a save.

- **Fixing your compositor config is safer.** Retiring conflicting lines
  changes all files or none, keeps Windows line endings, refuses lines that
  changed since the scan and no longer waits forever for a stuck checker; the
  include line is only taken back if you haven't edited the file meanwhile;
  Config doctor reports a rollback that failed instead of claiming success
  and keeps 20 backups.

- **Downloaded fonts are checked.** Studio installs fonts from a pinned
  release and refuses a file whose checksum differs.

- **Smaller fixes.** Setting a default app or an autostart entry no longer
  replaces a file Mandara couldn't read; autostart ids can't point outside
  the autostart folder; with no home folder Mandara writes nowhere instead of
  into `/tmp`; saving no longer waits forever on another process's lock;
  the theme list is read once instead of on every lookup.

- **The lock screen can no longer get stuck on "Checking…".** If the password
  check hangs, the lock screen gives up after 30 seconds and says so, and
  you can press Esc to cancel a check that is taking too long. If the check
  itself crashes, you get a clear message and can try again.

- **The screen locks at once.** The lock is requested before the lock
  screen's look (wallpaper, widgets, fonts) is loaded, so a slow disk or a
  broken wallpaper can no longer delay it. Until the look is ready the screen
  is plain black.

- **A lock screen that keeps crashing is replaced by a plain one.** After
  five crashes in a minute Mandara starts a bare lock screen with the default
  look instead of leaving the screen without one. If that fails too, the
  session stays locked and `mandara msg lock` from a TTY starts a new one.

- **The lock screen clock shows seconds on time and no longer wakes the
  computer every second for nothing.** The idle lock screen now wakes only
  when the clock changes: once a minute, or every second when the clock or a
  widget shows seconds.

- **Restarting the shell while the screen is locked no longer forgets the
  lock.** Video wallpapers and widgets stay stopped behind the lock screen,
  and the unlock is noticed when you enter your password.

- **Your password is wiped from memory more thoroughly,** on the lock screen
  and in the authentication dialog, including characters you typed and then
  deleted.

- **The lock screen uses less memory and CPU.** Outputs that stay black no
  longer build a copy of the wallpaper, text is no longer copied on every
  frame, a stalled keyboard no longer replays a burst of repeated keys, and
  unplugged keyboards and mice are released properly.

## 0.37.0 — 2026-11-22

Mandara speaks Italian: Studio, the shell and Mandara Login all follow
*Italiano* (`it_IT`).

### New

- **Mandara speaks Italian.** Choose *Italiano* in Studio → General →
  Language, or follow the system language (`it_IT`). The shell, Studio and
  Mandara Login are translated, and the Qur'an plugins show the Piccardo
  Italian meanings.

## 0.36.0 — 2026-11-20

Studio can randomize the wallpaper change effect on every switch, so transitions no longer stay stuck on one style.

### New

- *Studio → Wallpaper → Fit & effects* (and *Motion → Wallpaper change*) has **Random transition each change**: each wallpaper switch picks a different effect; your chosen transition is kept for when the toggle is off. Slideshows that use their own transition are unchanged.

## 0.35.3 — 2026-11-19

Qt and KDE Mandara colour schemes keep readable text in Dolphin and friends, and logging out of Niri quits the compositor cleanly so the greeter can take the next login.

### Fixed

- KDE / Qt Mandara colour schemes include Plasma `ColorEffects` groups, keep View / Window / Header text at WCAG AA contrast, and selecting Qt theming points qt6ct / qt5ct at Mandara's palette — Dolphin folder labels and other Qt text stay readable on dark surfaces. (#207)
- Log out on Niri (and Hyprland / Sway) asks the compositor to quit first instead of only calling logind `Session.Terminate`, so `niri.service` stops cleanly and the greeter accepts the next login. (#209)

## 0.35.2 — 2026-11-18

The lock screen stays up on fractional-scale MangoWM, idle locking no longer panics when the fade overlay closes, Community lists the third-party plugins you already have, and Develop no longer treats marketplace installs as your work-in-progress.

### Fixed

- On fractional output scales (for example 1.5×), the lock screen attaches buffers at scale 1 with a viewport destination, so Wayland no longer rejects a buffer that is not divisible by an integer scale. (#205)
- Closing the idle fade overlay before lock uses a window refresh instead of `request_animation_frame` outside paint, so automatic locking no longer panics the shell. (#205)
- Studio → Plugins → Community shows installed third-party plugins on this system even when GitHub has nothing new to list, and reopening Community starts its search immediately.
- Studio → Plugins → Develop's badge and Validate list only `plugins-dev` work; marketplace installs stay on Community and Installed.

## 0.35.1 — 2026-11-18

The audio panel shows the Bluetooth codec, Discover shelves third-party plugins, Looks no longer leave a tall bar behind, and volume / KDE colour sync are clearer.

### New

- The audio panel shows the negotiated Bluetooth codec beside the device name. Thanks [@tekwiz99](https://github.com/tekwiz99). (#203)

### Fixed

- Studio → Plugins → Discover lists third-party plugins on their own shelf, not only under New & updated.
- Switching from a tall bar Look (Expressive, Taskbar, …) to a plain Look no longer keeps the tall height.
- Volume keys stuck at 100 % with “Allow above 100 %” on: Studio explains that a compositor bind (often `wpctl -l 1.0`) can cap them, and Mandara’s skipped-bind notes say how to fix it. (#201)
- KDE / Plasma Mandara colour schemes include the inactive header group so Dolphin and other apps keep readable text on dark headers. (#201)

## 0.35.0 — 2026-11-17

Community plugins gain scoped file reads, online thumbnails and live wallpaper controls in Studio.

### Improved

- Community plugins can read files in folders you approve, fetch bounded images from approved HTTPS hosts, and refresh launcher results when a reply arrives. Studio can suggest Steam Workshop folders for approval and start or stop plugin live wallpapers through the shell. Revoking access cancels older requests even when the same permission is quickly restored. (#196)

### Fixed

- Bluetooth catches up with adapter and device state after waking from sleep, even during a burst of discovery signals. Temporary read failures preserve the last known state, and `bluetooth refresh` rereads it without restarting the shell or connecting devices. (#200)
- Plugin cards use one compact Update button, with actions that wrap inside their cards. Updates recheck release downloads, retire stale offers and keep installed plugins when a repository or release becomes unavailable.
- The dock explains when Hide is unavailable because the compositor cannot minimize windows, including on Niri. (#198)

### Under the hood

- Fresh builds fetch pinned Git dependencies through Git itself, avoiding the embedded client's download failure on Nix runners.

## 0.34.1 — 2026-11-16

The shell recovers from unexpected display shutdowns, and Studio makes community plugins easier to browse and manage.

### Fixed

- The plugin store shows released names and descriptions before installation, keeps one card per marketplace plugin, and asks for missing permissions after installation. Update buttons appear only for newer releases and stay inside their cards; background refreshes preserve existing entries.
- Studio remembers its window size when reopened.
- An unexpected display-loop shutdown no longer quietly stops the shell's restart supervisor. Warnings and crash errors also reach the system journal when the desktop discards terminal output, keeping non-English text intact when long messages are shortened.

### Under the hood

- Nix checks and cache builds reserve memory for the hosted job agent, keep compiler memory pressure within Nix's own process group, and record resource diagnostics. Full release optimization is preserved.
- Command cleanup checks handle a child disappearing during inspection, avoiding a spurious failure on busy runners.
- The demo sandbox keeps Mango's config in its native home-based location, so display changes pass the same configuration checks as a normal session.

## 0.34.0 — 2026-11-15

Studio refinements, optional bar and dock effects, richer third-party plugins, and a responsive launcher.

### New

- Bar items can be live chips: Resources shows labelled numbers, tiny live graphs or one inline chart of CPU and memory; Notifications shows your latest notification and the count; Network shows the network name and signal; Bluetooth shows your connected device and its battery. Pick a look under *In the bar* in each plugin's settings, or with `mandara msg bar display`; nothing changes until you do.

- The dock can be made of liquid glass, lift or highlight the icon under your pointer, glow under running apps and show app names after a delay you choose. The taskbar gains a glass tray, app names, window counts, a raised focus style and coral for apps that need you. All of it is off until you pick it.

- A fine grain texture for Studio, cards, bars, the launcher, panels, the dock and the taskbar, each with its own style (fine, film, paper fibre or speckle), strength, size, contrast and colour, kept subtle. Find it under Themes → Components → Grain; it is off until you pick a style.

- Third-party plugins can play live wallpapers, such as Wallpaper Engine scenes, with `linux-wallpaperengine` installed. Grant a plugin your Workshop folder once and it can show every project inside it, with titles and previews. Live wallpapers are a separate permission, start only when you click, pause when the desktop is hidden, and stop when you choose another wallpaper. Desktop widgets stay above them.

### Improved

- Studio's About, Maintenance, Profiles & Backups, Privacy, Date, Time & Location, Power & Idle, Network & Bluetooth, Audio & Media, Dock and Plugins pages share one calmer design: every page has a header that says what it is for, settings sit in grouped lists divided by fine lines, and states show as a small dot instead of coloured badges. Page names are now in Title Case.

- The Plugins page keeps its tabs, search and categories in one toolbar, and its categories in a single row that scrolls.

- The lock screen's design picker shows the same six previews as the login screen.

- About shows the latest five releases under What's new and keeps only those in memory; the full history is a click away.

- Typography opens with a live specimen of your interface, display, Arabic and monospace fonts, drawn in each face at your weight and size.

- In right-to-left languages Studio's close button sits at the outer edge of the title bar.

- Studio → Input now offers every keyboard layout and variant your system has, including the rarer ones such as Arabic (ErgoArabic), Arabic with 4th-level extensions and Sun Type 6/7, marked *Extra*; searching a variant's name, like “ergoarabic”, finds its layout.

### Fixed

- Plugin live wallpapers follow pause rules with either wallpaper renderer. Pending scenes cancel when superseded, and renderer helpers stop after a shell crash.

- Parallel Config doctor checks no longer collide when creating their private runtime folders.

- Scrolling list views in third-party plugins no longer flicker back to their first rows after you stop scrolling.

- When KWin is installed without Plasma's login session, `mandara setup --compositor kwin` and the installer now explain why the login screen can't offer it and name the package to install, and setup says when `--autostart` is needed for Mandara to start inside Plasma.

- The launcher stays responsive while a slow network or external drive loads recent files, usage history, wallpapers, or the app and icon catalog. Thanks to @is-suzart (#193).

### Under the hood

- The plugin guide gains a design and quality standard for everyone writing third-party plugins, and a strict version for AI coding agents: a designed hierarchy, polish passes on real screenshots, bounded memory and idiomatic Rust.

## 0.33.0 — 2026-11-15

Install apps from any tar archive, tidy up the download afterwards, and skip the compile on NixOS.

### Improved

- The App Installer takes plain `.tar` and `.tar.bz2` archives, and recognises every archive by what it really is, so a download no longer needs renaming to `.tar.gz` first.
- Once an app is installed, the installer offers to move the file you installed it from to the Trash. Choose *Keep the file* or *Move it to the Trash* under Studio → Plugins → App installer → After installing to skip the question.
- NixOS can download Mandara prebuilt instead of compiling it. Turn on `programs.mandara.binaryCache.enable`, or accept the cache when `nix run` asks; it applies when your Nixpkgs matches a current NixOS channel.

## 0.32.1 — 2026-11-15

This update fixes session selection in Mandara Login.

### Fixed

- Clicking a session in Mandara Login now selects it.

## 0.32.0 — 2026-11-15

Third-party plugins can now become part of the desktop itself: rich native
views, Studio tabs, launcher results, commands and the desktop's services,
each behind a permission you grant and can take back.

### New

- Third-party plugins draw rich native views with text fields, switches, sliders, segmented controls, grids, virtual lists, images and charts, in your theme, light or dark, and in right-to-left languages.
- Plugins can add their own tabs to Studio's Themes, Bars, Desktop and Wallpaper pages, offer launcher results, size their own panels, and offer commands you can run with `mandara msg plugins run`, bind to shortcuts or use in hooks, skills and agents.
- Plugins can ask for what's playing, media controls, wallpapers, pictures in folders you choose, windows, workspaces, system load, the clipboard, notifications, on-screen displays, desktop events, timers, other plugins and one web address at a time. Each one is off until you switch it on in Studio → Plugins → the plugin → Permissions, and you can switch it off again at any moment.
- Every third-party plugin page and store card links to its source code and to where you can report an issue.
- The moon-phase example plugin is a full showcase: a rendered moon for every phase, a look-ahead slider, an illumination chart, coming full and new moons, a moon calendar tab in Studio → Desktop, `moon ` results in the launcher and a full-moon reminder.

### Under the hood

- Sensitive plugin actions (reading the clipboard, opening a page, setting a wallpaper, closing a window) only work right after you click or type in that plugin, plugin views, requests, queues and launcher time are bounded, and the compliance check now tries every new kind of plugin view.
- The plugin interface is now one contract (`mandara:plugin@0.2.0`) with a single `render` for every surface. Third-party plugins built for the earlier interface no longer load until their authors rebuild them against the updated guide.
- Two programs loading the same plugin at once can no longer crash on a half-written compiled-plugin cache.


## 0.31.0 — 2026-11-15

Matching login and lock designs, and room to work with compositor shortcuts.

### Improved

- Login and lock settings share one **Login & Lock Screens** page with separate tabs. Existing page links keep working.
- All six login designs are available on the lock screen, including Midnight card, Ghostline, Chrome Halo and Meridian. Each screen keeps its own selection.
- Compositor shortcuts fill the available space, with a separate value editor, clearer key chords and conflict hints. Clean selections switch directly; unsaved changes stay protected.

## 0.30.2 — 2026-11-14

Keep your own NixOS channel when adding Mandara.

### Fixed

- NixOS and Home Manager build Mandara with the host's packages. The install guide keeps your existing Nixpkgs input, kernel and driver configuration; standalone runs use the tested NixOS unstable channel.

## 0.30.1 — 2026-11-14

This update repairs MangoWM startup and improves compatibility with older
graphics hardware, and removes the empty frame around Studio Looks.

### Fixed

- MangoWM autostart now works when the compositor is using its system defaults without a user config. Setup keeps the defaults in a validated user copy, handles TOML and separate XDG directories, and reports missing startup connections instead of silently passing (#174).
- Older OpenGL GPUs can use the existing compatible renderer instead of being rejected for storage-buffer or compute features that the interface does not need (#174).
- Studio Looks keep their spacing inside the painted window instead of leaving a translucent rectangle around it. Dialogs stay clipped to the same frame.

### Under the hood

- Compositor status follows startup includes off the UI thread.
- Nix checks reserve more build headroom during optimized linking.

## 0.30.0 — 2026-11-14

Give Studio its own look, take control of app permissions and keep a way
back with backups and snapshots. Compositor shortcuts can be edited safely,
and more apps can follow your colours.

### New

- **Chat with your own AI server.** Local AI connects to Ollama, llama.cpp, Jan, LM Studio, AnythingLLM workspaces and compatible servers, with streaming replies, Stop, Copy and a chat that clears when closed. Existing Ollama memory controls remain available.
- **Keep a way back.** Backups brings encrypted backup history, restore-to-copy, native Btrfs snapshots and reviewed disk cleanup into one optional plugin.
- **See what each app can reach.** App permissions shows Flatpak sandbox grants and lets you change personal overrides with backups and Undo. Both new plugins ship switched off.
- **Give Studio a look of its own.** Themes → Studio brings nine window designs, from quiet glass and paper to cut corners and bold ink. Refine its sidebar, controls, colours and fonts independently; desktop Look changes leave it as you chose it.
- **Edit your compositor's shortcuts in Studio.** Keyboard shortcuts → Compositor finds the running compositor and its native bindings. Edit individual values, see clashes with Mandara's shortcuts, and save with backups, validation and Undo. Computed bindings stay read-only with a reason.

### Improved

- Local AI gets a quieter toolbar, a searchable model drawer, lighter conversation styling and one composer with clear Send and Stop states.

- The Nix flake defaults to stable NixOS and downloads Nixpkgs from the official channel archives. Stable, unstable and the older 25.11 configuration are checked separately.
- **Find Helium by name.** Its shared browser theme is searchable in Other apps. GTK colours also reach Celluloid and Rufin Flatpaks; Rufin follows them with its theme and accent set to System.
- **Quieter Studio windows.** The name appears once, traffic-light buttons sit closer together, and preset previews keep their own colours, controls and surface details. Window buttons respect the compositor's supported actions.

### Fixed

- Storage reviews stay visible until you choose Continue or Cancel. App permissions preserves spaces in folder names and explains disabled XDG folders; shortcut discovery follows variable-defined Sway includes and every mode that loads MangoWM's managed settings.
- Shortcut scans preserve repeated MangoWM includes, escaped Sway variables, nested quotes and numeric filename escapes. Snapshot paging stops at the last page, escaped folder names remain readable in App permissions, and Undo preserves files replaced by another editor.
- Backups keeps completed restore locations across tabs and unrelated disk jobs, refreshes snapshot lists after changes and handles checks and restores with older distribution packages. Cancelled cleanup previews stay dismissed, and revoked app permissions remain available to turn back on. Broad host, full-root and equivalent folder grants lock overlapping permission controls.
- Stash summoned by a drag or shake shows only its drop zone until something lands in it. Standalone shelves keep their usual controls, and long shelf-menu options wrap within their rows.
- Stopping Local AI keeps any partial reply without displaying a false error, including while it connects or waits for the model.
- Backup histories keep the newest entries across source groups, literal repository names stay excluded, and cleanup previews leave shared files untouched. Conditional app permissions stay locked together so switching one off cannot expose another route.
- Long labels and shortcuts in the desktop's circular menu now wrap or shorten inside the centre circle, with padding that also holds at smaller sizes and in Arabic.
- Restoring your Look puts plugins back in their original top and vertical bar groups, including Raml Tram's middle rail. Hidden groups no longer create duplicate placements.
- NixOS Updates checks the default configuration before offering a rebuild or changing flake inputs. Supported actions stay available, unavailable ones explain why, and rollback uses an existing generation without needing the original build configuration. Flatpak updates remain available independently.
- The keyboard-layout badge now shows Niri and Hyprland's current layout at startup and follows switches immediately, including on NixOS.
- Source builds on NixOS now include the compression library needed by the Rust dependencies. Thanks to Abdellah Azarfane for the report and workaround (#173).
- Large shortcut configurations respect the retained-memory budget, sparse includes keep their valid files, and unrelated Niri edits preserve native shortcut conflicts. Sway environment include lists, named Hyprland submaps and linked Lua drop-ins retain their native behavior.
- Container network mounts no longer prevent Backups from listing storage, and Snapshots waits for its first read before showing an empty list.
- Backup, app-permission, model-loading and Local AI chat commands wait for their real operation deadlines instead of giving up after fifteen seconds.
- Optional Niri includes and MangoWM TOML modes keep their native shortcut conflicts. Scan-limit messages follow your language. App permissions rechecks effective grants before saving, and backup tabs retry cancelled reads without leaving an empty review or an outdated permission warning.
- **Non-Latin shortcut keys no longer crash the editor.** Arabic and other Unicode keys can be inspected safely.
- **Shortcut edits stay with the selected binding.** Labwc lists the bindings it recognizes and preserves unsupported nested chains. Oversized or ambiguous configurations explain why editing is unavailable. Hyprland checks use the variables active at each binding. Included files and continued blocks keep their shortcuts.

### Under the hood

- Backup safety checks cover parallel operations as well as interrupted cleanup.
- Nix CI gives optimized linking bounded swap space and limits competing builders, preserving the same release optimization settings.
- Discarded panel hosts no longer keep close watchers alive. Shared backup and permission views release their data after the last visible panel closes.
- Keep native shortcut checks and release manifests clean on current Rust and FreeBSD builds. Lock and file-watch checks handle concurrent process launches and directory replacement reliably.

## 0.29.0 — 2026-11-13

More apps can follow your colours. Desktop changes stay put. Display
settings survive a new Look and a fresh start. More widget controls do
what they say.

### New

- **More apps can follow your colours.** Browse app-template catalogs in Studio → Themes → Other apps, install only what you need, or write your own template. Installed templates follow every Mandara palette offline, with light/dark colours, custom colours, setup commands, browser integration and KDE schemes. Setup commands are optional; errors and managed-file restoration are visible in Studio. (#123)

### Fixed
- Save retries keep pending changes across background reloads, and interrupted app-import cleanup keeps its recovery records until removal is saved.
- Display edits made during Apply stay in your draft. Browser font changes handle comments and quoted CSS values, and failed configuration syncs stay retryable.
- Minute-based desktop widgets keep updating when shown on their own. Display drafts preserve edits made by other apps, and identical monitors keep their separate settings.
- App-template entry controls work from the keyboard, native actions appear in the approval review, and browser font changes preserve surrounding CSS.
- Updated app imports preserve personal lines, and recovered changes are saved before their recovery records are cleared.
- Failed compositor rollback keeps the original check error and points to any recovery copy.
- App-theme read and undo failures keep their recovery records for retry, including restored symlinks.
- App-template controls and paging arrows follow right-to-left languages.
- App-style changes can recover after an interruption, and a queued browser request cannot turn styling back on after you switch it off.
- Saved display profiles keep their identity when renamed, and reconnecting a monitor on a reused port keeps each monitor’s own preferences. Failed saves and display reverts can be retried without losing undo history.

- **Desktop changes stay put.** Late saves from Studio no longer bring back removed widgets or discard unrelated edits. System-monitor titles, text alignment and visualizer appearance controls now reach their rendered layouts; controls that need a header explain why. Calendar and measurement-unit changes refresh cached widget layouts immediately, and an explicitly chosen font also reaches fixed digit and caption layouts. “No date” removes the full caption on mechanical clocks; the word clock explains its time-only layout.
- **Display settings survive a new Look and a fresh start.** Studio and shell commands share one Keep/Revert countdown, preserve unrelated display edits and remember kept arrangements independently of compositor keybind or layout management.
- **More widget controls do what they say.** Notes use your chosen text colour on paper sheets, dotted monitor gauges can also be wavy, and a continuous audio wave explains why its gap control is locked.

### Improved
- App templates show their file destinations and commands before you enable them, with a keyboard-accessible review list. Updates ask for another review, and sharing a browser palette with other apps requires your explicit approval.

- **A friendlier introduction to Mandara.** The README gets shorter, clearer copy while keeping every screenshot, feature list and gallery layout.

- **An easier Look picker on the website.** Search the collection or step through it beside the desktop preview, with the same colour swatches and live palettes. The website and guides now reflect all 19 bar presets and 86 built-in plugins, including Taskbar.

### Under the hood

- Compositor theming preserves edits and symlink changes made while its native checker runs.
- Hidden desktop widgets stop scheduling clock ticks, and cached widget paints avoid temporary settings and font copies.
- Build cleanup keeps libraries used by running tests and doctests, even after Cargo releases its build lock.

## 0.28.3 — 2026-11-12

Mandara runs smoothly in virtual machines with 3D acceleration.

### Fixed

- **Smooth in virtual machines.** In a virtual machine with 3D acceleration but no Vulkan (GNOME Boxes, for one), Mandara picked a Vulkan renderer that runs on the processor and every frame crawled. It now looks for a real graphics card on Vulkan and OpenGL first, and uses OpenGL there.

## 0.28.2 — 2026-11-12

Changing display scale keeps the shell running.

### Fixed

- **Changing display scale keeps the shell running.** Applying a scale such as 125% after 150% in Studio no longer closes Mandara when its display surfaces are replaced, including when the dock is off. The shell also stays running when every display is temporarily disconnected.

## 0.28.1 — 2026-11-12

Mandara OS now follows every release.

### Fixed

- **Sound themes play again.** Shell sounds and Studio's previews could play in complete silence when your mixer's "System sounds" level was muted, as many desktops leave it. Mandara's sounds now follow only their own switch and volume, and a sound that really can't play leaves a clear line in the log.
- **Sound theme cards keep everything inside.** Play buttons, badges, the level outline and long names no longer spill past a card at any window size; buttons wrap to a second line on narrow cards.
- **Boot look shows your splash.** The splash in use and the other splashes installed on your system now show their picture, "Your boot" shows the splash and menu you have now, and an installed splash applies without downloading it again. Theme cards got even picture sizes and clear Active and Installed badges.
- **Icon and cursor cards no longer flicker on hover.** The lift now moves only the card, not the spot your pointer is tested against, so a card stays raised smoothly instead of bouncing at its lower edge.

### Under the hood

- **Every release now builds Mandara OS.** When a new version is published, the Mandara OS image is rebuilt around it automatically.

## 0.28.0 — 2026-11-12

Six new motion presets with their own choreography:. Studio → Motion shows
every preset as a tile. Window animations for MangoWM, Niri and Hyprland
0.55+:. Dock animations you can choose:.

### New

- **Six new motion presets with their own choreography:** Corniche tide, Lighthouse sweep, Felucca drift, Magnetic, Mercury and Raindrop. Content can rise like a swell, sweep in row by row, drift in on a slant, snap into place, stretch like liquid metal or drop in with a bounce.
- **Studio → Motion shows every preset as a tile** with a line on how it feels; point at one to preview it. New Choreography controls (Entrance, Cascade, Liquid stretch, Parallax) shape how panels, sidebar cards, the launcher, notifications and on-screen displays come in. Reduced motion turns them off.
- **Window animations for MangoWM, Niri and Hyprland 0.55+:** pick Fade, Swell, Beam, Drift, Snap, Liquid or Drop and a speed on the Motion page. They're written only to Mandara's drop-in and checked by each compositor's own checker.
- **Dock animations you can choose:** launching apps bounce, pulse or send out ripples; apps asking for attention bounce, pulse or wiggle; open-app dots grow in and shrink away; icons dip when a window minimizes; icons grow in, shrink out and slide over when you add, remove or reorder them; and the dock slides, fades or zooms in and out. Pick each in Studio → Motion → Dock.
- **New wallpaper transitions drawn on the GPU:** Ripple, Tide, Tear, Glitch, Shatter and Dissolve, starting from the centre or the pointer, with their length set on the Motion and Wallpaper pages. They play on the default wallpaper too.
- **Sketch wallpaper transition:** the new wallpaper's outline is drawn first, its subject first when Mandara has a depth mask for it, then the image fills in with a fade, a watercolour bleed or a wipe along the strokes.
- **Presets carry their personality further:** the six new ones also set matching dock animations and wallpaper transitions (on by default), and window animations if you switch that on. `mandara msg motion presets` lists them and `mandara msg motion preset <id>` applies one.
- **Your own Looks.** Change anything after applying a Look and Mandara keeps it as a Look of your own ("Corniche Dusk · Custom", renamable), stored as just what you changed, so it follows improvements to the original. Save, rename, duplicate, delete, export and import Looks in Studio → Themes → Looks or with `mandara msg look …`. Look files are small, carry nothing personal and are checked strictly on import.
- **Thirteen new Looks**, one on every bar style, plus Redmond (a Windows 11-style taskbar desktop), Cupertino (a macOS-style menu bar and dock), Library Desk, Zen (a hidden pill with hot corners) and Ink Rush, a cel-shaded comic desktop set in the Bangers comic face (SIL Open Font License; Studio → Maintenance fetches it with Mandara's other fonts).
- **The Taskbar bar style:** your pinned and running apps centred next to the launcher, with a stacked clock and date, in Studio → Bars → Presets or `mandara msg bar style taskbar`.
- **Ink style:** ink outlines, hard shadows and halftone or hatched shading for the bar, panels, launcher, dock, notifications and cards (Studio → Themes → Fine-tune → Ink).
- **Speech-bubble notifications.** With the ink style, notifications can pop up as comic speech bubbles whose tail points to the notification corner; Ink Rush turns them on.
- **Comic burst** wallpapers in the wallpaper generator.
- **Sound themes.** Studio → Themes → Sounds installs, previews and applies desktop sound themes (freedesktop, Ocean, Oxygen, Ubuntu, elementary, COSMIC, Deepin, Materia, or your own folder, archive or link), for Mandara's own sounds and, with Apply to apps, GTK and KDE apps. Opt-in; `mandara msg sound …` scripts it.
- **More shell sounds:** locking and unlocking, drives plugged in or removed, emptying the Trash, brightness ticks and finished installs, each with its own switch. Do not disturb now quiets the ones that come unasked.
- **Stash**: floating shelves you drop anything onto (files, folders, pictures, text, links, any data) and drag back out into any app. Summon one by shaking the pointer over the desktop, bar, dock or a panel, with an edge catcher, the bar item, the tray, a keybind or `mandara msg stash new`. Shelves move to any display, resize, minimize to the bar or tray, and stay until you close them, even across restarts. Opt-in in Studio → Plugins.
- **Stash's edge catchers** are off by default and only allowed on an edge nothing else uses. Studio names what uses an edge, offers to turn it off or move it, and asks which one keeps an edge when something later wants it.
- **Boot look** (opt-in): restyle the boot menu (GRUB, Limine, rEFInd) and the boot splash (Plymouth) with popular themes or your own SVG or picture, in Studio → Themes → Boot or with `mandara msg boot …`. Every change shows its plan first, asks for approval, is backed up, is checked with the bootloader's own tools, and can be restored in one click.
- **Icon themes.** Studio → Themes → Icons offers fifty popular open-source icon sets. Each downloads only when you pick it and installs only if its checksum matches. Apply sets your launcher, dock and tray icons and your apps' icons in one go, and *Follow your desktop* puts back what was there.
- **Install your own cursor and icon themes** from an archive, a folder or a link. A link has no known checksum, so Studio asks before downloading it, and nothing inside a theme is ever run.
- **Right-click the desktop for a ring menu.** Icons on chromatic glass bloom out around the pointer, and a glowing arc follows it. Add widget opens your widgets by shelf (clocks, music, system, productivity, weather and more), each with its own icon. Hold the right button and flick toward an item to pick it in one motion, even through the shelves, or use the arrow keys. Prefer the old list? Switch back in Studio → Desktop → Context menu.
- **Studio → Desktop → Context menu**: choose the ring or the classic list, which items show and in which order, add your own programs, and set the ring's size, labels, gesture, glass and animation, with a live preview.
- **labwc joins the supported compositors.** On labwc 0.8.3 and later, the bar's workspace pills show your workspaces and switch to one when you click it, and the window title, window list and displays follow labwc too, over standard Wayland protocols without ever making the bar wait. labwc keeps its settings in `~/.config/labwc`, so Mandara writes nothing there: add `mandara &` to `~/.config/labwc/autostart` to start it with labwc. labwc doesn't say which workspace a window is on, so the pills can't show which ones have windows, and the layout pill can't change labwc layouts.
- **COSMIC joins the supported compositors.** In a COSMIC session the bar shows each display's workspaces, switches to one when you click it, marks the ones with windows and can move a window to another workspace, and the dock and window switcher list COSMIC's windows too. COSMIC keeps its settings in COSMIC Settings, so Mandara writes nothing there: add `mandara` in COSMIC Settings → Applications → Startup applications, and switch COSMIC's dock off there if you only want Mandara's.

### Improved

- **Studio shows previews of Looks and themes by default**, and draws each Look's preview only while it's on screen.
- **Ink outlines stay strong in dark mode**: a light ink over a dark hard shadow.
- **Cursors and Icons get their own tabs on Themes.** While a plugin is off, its tab shows what it does and one button to turn it on. The cursor gallery gains search, a Dark / Light filter, cards that lift under the pointer, a busy cursor that animates while you hover, and your installed themes as cards.
- **Side bars and the sidebar are set up in one Sidebars tab.** Studio → Bars no longer has two look-alike tabs: Sidebars shows what each screen edge holds (nothing, a side bar, which is a slim bar of items, or the sidebar, the panel that slides out with tabs and cards) with small previews, and below it only the settings for what you picked. An edge never ends up with both, the sidebar moves when you give it the other edge, and the rail that Expressive and Raml Tram join to the bar points you to its preset. Old links such as `mandara studio bars/side-bars` and `bars/sidebar` still lead there, and sections you opened or closed stay that way.
- **Studio's Desktop widgets page is now Desktop**, with Widgets, Cards & visualizers and Context menu tabs. Old links still open it.
- **Counts on bar items sit neatly on round buttons and rails.** Unread notifications, updates and crash reports no longer spill off the item, keep a steady width, and read 99+ past 99 instead of a stuck 99.

### Fixed

- **The dock's attention bounce keeps calling in bursts** instead of stopping after the first, and a launch animation ends on time even when the app never opens a window.
- **Changing a bar preset or a Look no longer removes your desktop widgets or the bar items you added.** Your widgets keep their places and settings, your items stay where you put them, the plugins they need stay on, and *Restore my look* keeps what you added while a Look was on.
- **Expressive and Raml Tram show the workspaces once, down their rail.** Picking them while keeping your items no longer leaves the workspaces (or the screenshot button) on the bar as well, and setups that already picked them are tidied up on update.
- **The launcher in Expressive and Raml Tram sits in the corner where the bar meets the rail**, centred, at every bar size and edge, and Studio's preset cards show it there.
- **System monitor brings its stat blocks, meters and rates, and switches their plugins on**, even when you keep your items, from Studio or `mandara msg bar style system-monitor`; picking another preset takes them away again.
- **The window list no longer keeps a CPU core busy after its connection closes.** When the compositor went away or the window service shut down, the background thread behind the dock and window switcher could spin at full speed; it now stops.

## 0.27.0 — 2026-11-11

Aqueous joins the supported compositors (#162). The password dialog no
longer freezes, and asks once instead of twice. Changing a display's scale
no longer makes the top bar disappear.

### New

- **Aqueous joins the supported compositors (#162).** On Aqueous the bar's workspace pills now show each display's workspaces and switch to one when you click it, and the window title, displays, keyboard layout, window moves and the Overview hot corner follow Aqueous too, all over its own IPC socket without ever making the bar wait. Aqueous keeps its settings in its own files, so Mandara writes nothing there; the layout pill can't change Aqueous layouts, because Aqueous has no command for that yet.

### Fixed

- **The password dialog no longer freezes, and asks once instead of twice.** When two requests came back to back (Studio refreshing its admin helper, then applying your login screen, or the update manager doing the same before updating), the second dialog lost the question polkit had already asked and waited forever, so your password went nowhere until you cancelled and tried again. A request that arrives while the previous dialog is still closing now keeps its prompt, and refreshing the admin helper happens in the same approval as the action itself. A system update on Arch with AUR packages still asks a second time for the AUR step, because that one goes through `sudo`.
- **Changing a display's scale no longer makes the top bar disappear.** Going between fractional scales (for example from 1.5 to 1.75) never resized the shell, so the bar ended up above the top of the screen. The shell now follows each screen's scale, and the wallpaper fills the screen again after you lower it.

## 0.26.1 — 2026-11-11

Applying a login screen from Studio no longer fails with "unknown variant
`logo`".

### Fixed

- **Applying a login screen from Studio no longer fails with "unknown variant `logo`".** Updating Mandara replaces your own copy without a password, but the root-owned copies it runs as an administrator stayed on the version they were first installed with, and an old one couldn't read the newer config. Studio now refreshes its admin helper when it's older than the Mandara you run (one extra approval, once per update), and applying the login screen also brings the login screen's own copy up to date, so the screen you see at boot reads what you designed.

## 0.26.0 — 2026-11-10

Mandara Login has three new looks that move the sign-in off the middle of
the screen: Ghostline, Chrome Halo and Meridian. The Productive bar is a
work desk of its own, on a portrait screen the login screen is no longer
drawn oversized, and the website is readable in every colour and never
wider than your phone.

### New

- **Three new login screen looks: Ghostline, Chrome Halo and Meridian.** Studio → Login screen → Looks now has six designs, three to a row, each with a small picture of where things sit. **Ghostline** puts the sign-in on the left in a bracketed wireframe panel on graphite, with live readouts (keyboard layout, uptime, time zone), a terminal password line that fills one cell per key, and a thin clock beside a ruler of the day on the right. **Chrome Halo** sets a light clock inside a slowly turning ring of iridescent light that brightens as you type, with a machined two-layer sign-in module and a pill button on the right. **Meridian** has no boxes at all: your name and password sit on one fine line across a calm dawn field, over enormous faint numerals, in light or dark. Every piece is also a setting you can mix into any look: clock faces, card styles, the terminal and recessed fields, the pill button, the HUD, prism and horizon overlays, and *Light colours*. All three work on FreeBSD too, and `mandara greeter --demo --look ghostline` (or `chrome-halo`, `meridian`, with `--scheme light` or `dark`) previews them.

### Improved

- **The Productive bar preset has a look of its own.** It used to be the Glass pills bar with a few items swapped. Now it's a work desk along the bottom edge: the focus timer and the window you're in sit in the middle, your to-dos and notes on the left, system load and the clock on the right, each group on a soft capsule of its own. Its card in Studio → Bars → Presets draws exactly that, and picking another preset afterwards takes the capsules away again.

### Fixed

- **The website is readable in every colour and never wider than your phone.** Every piece of text now meets the WCAG AA contrast minimum in light and dark, in all seven Looks: the notification caption, the FreeBSD and immutable-system cards' lists, links and label, the right-to-left language labels and the typed agent line, which disappeared completely in Pharos Ink. The design and its decorations are unchanged. On a phone the page stays exactly as wide as the screen: the turning shapes in the hero and the shortcut search box no longer push it sideways, at any width from 320 px up.
- **The login screen fits portrait screens.** On a screen turned upright, Mandara Login sized everything by the screen's height and drew it far too large. It now sizes by the shorter side, so a portrait screen looks like the same screen turned landscape.

## 0.25.1 — 2026-11-10

On FreeBSD, the login screen's power buttons no longer need the `operator`
group, which could read your disks. The website looks right on phones
again, and the text on the AI Shell Agent card no longer jitters.

### Fixed

- **The login screen on FreeBSD no longer needs the `operator` group, which could read your disks.** Mandara Login's Sleep, Restart and Shut Down buttons now go through ConsoleKit2 with one small polkit rule that lets the login screen's user do exactly those three things and nothing else. The next `mandara install` writes it and takes that user back out of `operator`, where 0.24 and 0.25 had put it, and tells you it did. The first press after boot no longer leaves the login screen waiting forever, and `mandara greeter power-rule` shows or undoes the rule.
- **The website fits phones again.** Its top bar is two tidy rows on a phone: the name with the Discord, Ko-fi and GitHub buttons, then the page links beside a small light / dark switch. The text on the AI Shell Agent card (and the NixOS, FreeBSD and immutable cards) no longer jitters while the shape behind it turns.

## 0.25.0 — 2026-11-10

Mandara runs on FreeBSD: every release now has a FreeBSD build, with its
system readings, updates and installer. On Arch, *Update all* updates your
AUR packages inside Mandara too. The System monitor widget shows NVIDIA and
AMD GPUs, files in the dock's Downloads open with your default app, and
the Trash opens in your file manager.

### New

- **Three new bar presets: Stanley Bridge, Pharos Beam and Raml Tram.** Studio → Bars → Presets has three more one-click bars named after Alexandria. **Stanley Bridge** splits the tile dock into three floating docks of squircle buttons that span the bottom like a bridge's arches. **Pharos Beam** hangs a narrow lantern of tonal tiles and scalloped accent buttons from the top edge. **Raml Tram** runs one line of flower stops along the top and down the left edge, a top bar joined to a rail. Each has its own little drawing on its card, everything in it stays adjustable afterwards, and picking another preset puts back exactly what it set. `mandara msg bar style stanley-bridge` (or `pharos-beam`, `raml-tram`) applies one from the terminal.
- **System monitor is a monitoring bar now, not Classic with other items.** The preset became a style of its own: a slim status line along the bottom edge where every reading sits on a square-cornered stat block, CPU and memory meters and network rates up front in the middle, in your monospace font. Its card shows a little strip of bar graphs, so it no longer looks like Classic's. `mandara msg bar style system-monitor` applies it.
- **App icons in the workspace buttons of every bar style.** The styled bars ignored *App icons* (Studio → Plugins → Workspaces): tags showed the plain pills, and on a rail only numbers. Now every style draws each tag as a button in its own shapes (a flower on Rail and Raml Tram, a cookie or circle on Expressive, a squircle on Tile dock, a burst on Pharos Beam, connected tiles on Segmented) with the icon of the app on it, the tag you're on in the accent and empty ones showing their number. Turning *App icons* off shows numbers only, as on the classic bar.
- **Your AUR packages update in Mandara too.** On Arch, *Update all* now runs pacman, then your AUR helper, then Flatpak, all in the Updates panel's one progress card instead of opening a terminal, and the AUR's own *Update* button updates just the AUR. Mandara uses the AUR helper you have (paru first, then yay, pikaur, Aura, trizen or CachyOS's Shelly), or the one you pick under Studio → Plugins → Updates → *AUR helper*. The helper always runs as you, never as root, and when it installs what it built, its sudo asks for your password in Mandara's own password dialog (once more after the system step, since sudo can't reuse that approval; the dialog says so). The card shows which package is downloading, building or installing, *Cancel* stops a build, and a package that doesn't build is named with the reason, with *Open in terminal* when it needs you.
- **`mandara install` on FreeBSD.** The installer recognises FreeBSD (and GhostBSD), installs everything from FreeBSD's own packages with pkg, turns on D-Bus and seatd in rc.conf and starts them, adds you to seatd's group so a compositor can open the seat, sets up the admin helper the FreeBSD way, and can install Niri, Hyprland, Sway or River Classic for you. What FreeBSD doesn't have (NetworkManager, BlueZ, monitor brightness over DDC/CI) is skipped with a short note instead of an error.
- **Your system at a glance on FreeBSD.** The process hunter, Resources, mini stats, the desktop system monitor and Studio's Performance page read FreeBSD's own counters, so CPU, memory, swap, load, uptime, temperatures (with coretemp or amdtemp loaded), drives and network traffic all show real numbers. Batteries come from UPower or straight from ACPI, brightness from FreeBSD's backlight devices, and the volume keys and sound panel drive FreeBSD's own sound system when neither PulseAudio nor PipeWire runs.
- **Network and power on FreeBSD.** The network panel shows your wired and Wi-Fi links from ifconfig and wpa_supplicant, updates the moment a link changes, and joins Wi-Fi networks without your passphrase ever showing up in a process list. Lock, sleep, restart and shut down go through ConsoleKit2, or through FreeBSD's own `shutdown` and `acpiconf` behind Mandara's password dialog. What FreeBSD can't do (Bluetooth, power profiles, hibernation, hotspots, and the plugins that manage systemd, coredumps, Linux sockets and Linux apps) is locked in Studio with a sentence saying why.
- **Mandara Login on FreeBSD.** Once greetd is built (it isn't packaged for FreeBSD yet; the guide shows how), `mandara greeter use mandara` switches login screens through rc.conf, reads greetd's config from `/usr/local/etc/greetd`, and *Unlock keyrings at login* writes PAM lines FreeBSD understands. Mandara's password dialog works with FreeBSD's polkit and ConsoleKit2 sessions too.
- **Mandara runs on FreeBSD.** Every release now comes with a FreeBSD build for FreeBSD 14.4 and newer on amd64, signed and checked like the Linux ones. The one-line install recognises FreeBSD, downloads that build (with FreeBSD's own `fetch` when curl isn't installed) and hands over to `mandara install`, and Studio → About → *Update now* keeps it current with small patches, just as on Linux. See the FreeBSD section of the install guide for the packages it uses and the compositors that run it.
- **The main menu in your bar's gaps.** On glass pills, the island, the micro pill, the notch and the *Segmented* and *Tile dock* styles, the space between the pieces belongs to the desktop, so a right-click there opened the desktop's menu. Turn on *Main menu in the bar's gaps* (Studio → Bars → Bar → Behaviour) and a right-click anywhere in the bar's strip opens the main menu instead. The desktop's menu is still a right-click anywhere else on the desktop, or one tile away on the main menu's Apps & tools page (*Desktop menu*). Off by default; full-width and side bars have no gaps, so Studio says so there.
- **A main menu rail as tall as the menu.** *Rail height* (Studio → Bars → Drop-down panels → Main menu) can stretch the main menu's rail to the height of the panel beside it. Its buttons spread out evenly from top to bottom, with equal gaps and the divider halfway between the pages and the shortcuts, and a mashrabiya lattice in the tiles' accent rises from the rail's foot and fades out on its way up, in every tile style, light and dark, and right to left. The rail still hugs its buttons by default.
- **Mandara installs on image-based systems.** On Bazzite, Silverblue, Kinoite, Bluefin, Aurora and the other Fedora Atomic images, on openSUSE Aeon, Kalpa and MicroOS, and on Vanilla OS, the same one-line install now puts Mandara in your home folder and adds only the system packages your image is missing, checked one by one so nothing it already ships is layered again. Everything that needs no reboot is set up right away; then, after one question, the missing packages go into your next image in one `rpm-ostree`, `transactional-update` or `abroot` step, and the installer tells you to restart. Mandara Login's greetd and cage come in the same step, and after the reboot it's one click away in Studio → Login screen. On SteamOS, whose system can't keep packages, Mandara installs into your home folder and tells you what it couldn't add. The Updates panel agrees: on these systems it shows your Flatpak updates and leaves the system itself to its own tool.
- **System updates on FreeBSD.** The Updates panel counts your package updates with pkg, and *Update all* updates the whole system right in the panel, behind Mandara's own password dialog. On a traditional base system it updates your packages with pkg, then your release's security and errata patches with freebsd-update. On a base system installed from packages (FreeBSD 15's VM and cloud images, or its installer's *Packages* choice) the panel counts the base system's updates too, and pkg updates it alongside everything else, never freebsd-update. Everything downloads first (and can be cancelled until then), then installs, with the same live phases, counts and log as elsewhere; a new kernel or kernel module suggests a restart, and a -STABLE system or a release past its end of life gets its packages updated with a clear warning about the base system.
- **Mandara runs on FreeBSD.** Every release now comes with a FreeBSD build for FreeBSD 14+ on amd64 (14.4 and newer, FreeBSD 15 included), signed and checked like the Linux ones. The one-line install recognises FreeBSD, downloads that build (with FreeBSD's own `fetch` when curl isn't installed) and hands over to `mandara install`, and Studio → About → *Update now* keeps it current with small patches, just as on Linux. See the FreeBSD section of the install guide for the packages it uses and the compositors that run it.

### Improved

- **Preset cards look like their bars.** The plain bar presets' cards now draw a dot for each item in each group, so a busy bar looks busy and Classic and Minimal no longer share one picture.
- **Fresh login and lock screen pictures.** The README and the lock and login guides now show Mandara Login in all three of its designs (Mandara with its emblem, Midnight card and Material You), the lock screen in its Mandara and Material You designs, and Studio's Login screen page with its three looks.
- **The System monitor desktop widget shows your NVIDIA GPU, and every reading is yours to pick.** The widget now reads its GPUs from the same place as the Resources panel, so NVIDIA cards (through `nvidia-smi`) show up next to AMD and Intel ones, with load, video memory, temperature and power draw, one line per GPU when you have several. Two new readings join the rest, **VRAM** and **Swap**, off until you switch them on. Pick what the widget shows in Studio → Desktop widgets → *Readings*, or right-click the widget in *Edit desktop* and choose *Readings* to tick them right there. A GPU reading your machine can't show is locked with the reason (no graphics card, `nvidia-smi` missing, or a card that doesn't report it), and the widget leaves it out instead of showing an empty row. Existing widgets look exactly as before.
- **Discord and Ko-fi in the website's top bar.** Join the community or support Mandara right from the floating bar, next to GitHub, in the page's own colours.
- **FreeBSD and immutable systems on the website.** The install section gets a FreeBSD card and an "Immutable? No problem!" card beside NixOS, each with how to install there. The "Ask in your words" card types its example without moving the text around it, and the bar styles' preview sits centred beside its list.
- **Mandara in motion, right on the homepage.** The website's first screen now plays a 40-second film: Looks recolouring the whole desktop in one click, the four bar styles, the launcher, panels springing open, live widgets, Studio changing colours as you watch, the Material You lock screen, and a nod to FreeBSD. It loops quietly with the sound off, *Sound on* plays its original soundtrack, and it loads only after the rest of the page.
- **The `!` shell agent uses far less memory and answers sooner.** Its compilers now read their weights straight from the model file instead of copying them into memory, and Qwen keeps its word table compressed. In our tests a Qwen request's private memory fell from about 1.6 GiB to under 700 MiB and FunctionGemma's from about 570 MiB to about 470 MiB, and an English request with Qwen shows its candidates in about a fifth of a second instead of over a second, because Qwen now loads after the search. The previews are the same as before.
- **A closed sidebar uses no memory for its cards.** Sudoku, 2048, Radio, Feeds, Reddit and every other sidebar card are now made when the sidebar opens and let go a moment after it closes: their views, rows, posts, pictures, timers and connections go, a game is saved and put away, a third-party plugin shown only in the sidebar is unloaded, and the memory goes back to the system. Before, every card was built at startup, even with the sidebar never opened, and stayed for good. Opening the sidebar is as quick as before, a quick close and reopen keeps the cards as they were, and anything you were in the middle of comes back: a half-typed task or list name in To-do, and in Notes the note you had open (in its editor, at the same spot), your search and a topic name you were typing.

### Fixed

- **Files in the dock's Downloads open again.** Clicking a file in a stack's fan did nothing: pressing on any file but the one next to the dock closed the fan before the click finished, and the files that did get through went to the desktop portal, which shows its own app chooser for files instead of using your default app and never said when that failed. Every file in the fan now takes the click, and files open straight in the app you picked for their type in Studio → Applications → Defaults, then your system's defaults (a type without an app of its own uses its parent's, so a `.log` opens in your text editor). Folders open in your file manager. If no app opens a file, or the app can't start, a notification says so and where to pick one.
- **The Trash opens in your file manager.** Opening the Trash from the dock handed `trash:///` to whatever claims that address. It now opens in your own file manager (the one in Studio → Applications, or your default for folders): Nautilus, Nemo, Caja, Thunar, PCManFM and PCManFM-Qt get `trash:///`, Dolphin gets `trash:/`, and COSMIC Files and any other manager get the Trash folder itself (`~/.local/share/Trash/files`, created if it's missing). A desktop widget that opens `trash:///` does the same.
- **The login screen preview keeps its buttons apart.** In `mandara greeter --demo`, the Midnight card's colour scheme switcher no longer sits on top of *Exit demo*: anything in a top corner moves just below the preview's buttons, in right-to-left languages too. The real login screen keeps the switcher where it was.
- **The Feeds and Reddit sidebar cards show up.** Both plugins came with a sidebar card, but Studio's *Add a widget* list, the *Add to sidebar* button on their plugin pages and `mandara msg sidebar tab widget add` didn't offer them, so you couldn't put them on a tab. They're there now, next to the Radio, Sudoku and 2048 cards, and a check keeps every future card on that list. The Reddit card also shows a *Find communities* button when you follow no community, instead of nothing at all.
- **Login screen backups only root can touch.** `mandara greeter use` kept its backups inside the login screen user's own folder, so that user could swap in a backup that `sudo mandara greeter restore` would then carry out. Backups now go to `/var/lib/mandara-greeter-backups`, which only root can change, and a restore runs only the service commands its switch could have made, for that switch's own login managers. Backups made by older releases still restore when root owns them and nobody else can change them.

### Under the hood

- **Mandara compiles for FreeBSD.** The whole workspace, its tests included, now builds for FreeBSD 14 (amd64) without a single warning, and the FreeBSD check in CI is a required one: a change that breaks the FreeBSD build can't land. The bar, panels and Studio use the same Wayland layer surfaces there as on Linux.
- **Mandara compiles for FreeBSD.** The whole workspace, its tests included, now builds for FreeBSD 14 and 15 (amd64) without a single warning, and the FreeBSD check in CI is a required one: a change that breaks the FreeBSD build can't land. The bar, panels and Studio use the same Wayland layer surfaces there as on Linux.

## 0.24.0 — 2026-11-09

Update your whole system right from the Updates panel. Pick how every
control looks, or set them all at once with a preset. Mandara Login and the
lock screen get a Material You design, the power menu can float as cards in
the middle of the screen, and four bar styles look nothing like the usual
strip. The Mandara emblem shows on the login screen again.

### New

- **Update your whole system from the Updates panel.** *Update all* now installs your updates right in the panel instead of opening a terminal: Mandara runs your distribution's own package manager (pacman, APT, DNF, Zypper, XBPS or apk) and asks for your password with its own dialog, then updates your Flatpak apps. You see each phase as it happens (refreshing, downloading 3/46, installing 12/46, running hooks) with a progress bar and the latest log lines, you can cancel while it's still downloading, and the update keeps going if you close the panel. When it's done you get a clear summary, a gentle "restart to finish" when the kernel or another core package changed, and plain explanations when something needs you (another program using the package manager, no network, a conflict, a full disk). Nothing is ever forced, and the AUR, image-based systems and the new *Run updates → In a terminal* setting still use your terminal.
- **NixOS generations in the Updates panel.** On NixOS the panel now lists your system generations (date, NixOS version, kernel, which one is running and which one booted) and your home-manager generations. Update your flake inputs or channels and rebuild with *Switch*, *Next boot*, *Test* or *Build only* while the build's own progress fills the bar, see which inputs changed, roll back or switch to any generation after a confirmation, compare a generation with the running one (changed packages and closure size), and clean up old generations, keeping the running and booted ones.
- **A Material You design for the login and lock screens.** Studio → Login screen → Looks has a third look next to Mandara and Midnight card, and Studio → Lock appearance has a new **Design** choice with it. Its colours come from your wallpaper (Material's tonal scheme from the picture behind, cross-fading when another person's wallpaper takes over); the clock is big and stacked, hours in a tone of your accent, and its variable weight grows from thin as the screen wakes; your picture sits in Material's scalloped twelve-sided shape, which turns a little with each key you press and morphs into a circle while your password is checked. The password field is Material's filled field (the hint floats up as you type, the line under it turns your accent or red), with a round button beside it that squares off while held, and the sessions and other people are Material chips and menus, with tonal power buttons. The shape password symbols, right-to-left languages and reduced motion all work as before. Every part stays editable in the Login screen's other tabs (new choices: *Hours over minutes*, *Hours in the accent colour*, *Weight while idle*, a *Scalloped* avatar, *Chips* for other users, a *Filled* field, a *Chip* session picker, *Tonal* power buttons, *Emblem in the accent colour* and *Colours from the wallpaper*), and the Mandara and Midnight card designs look exactly as they did.
- **Pick how your buttons, toggles, fields, chips, meters and cards look.** Studio → Themes has a new **Components** tab, next to *Colors & style*, for every control the shell and Studio draw. **Buttons** can be *Square*, *Expressive* (round at rest, the corners square off while you press and spring back), *Cut* (corners cut at an angle) or *Elevated* (a soft shadow that lifts on hover); **toggles** can be *Material* (an outlined switch whose thumb grows and shows a check), *Expressive* (the thumb stretches as it slides, check boxes round into circles as they fill, radio dots spring in) or *Round*; **text fields and search boxes** can be *Filled*, *Outlined* (the hint floats up into a gap in the outline as you type) or *Pill*; **chips and choices** can be *Material* (an outlined group with fine dividers) or *Connected* (separate buttons that round fully when chosen); **meters, progress bars and rings** can be *Material* (a gap and a stop dot), *Wavy* or *Segmented*, always in the same space as before; and **cards** get *Asymmetric*, *Square*, smooth *Squircle* or *Cut* corners and a *Raised* or *Outlined* style. The designs apply everywhere at once: panels, the sidebar, the main menu, the bar's resource rings and layout pill, notification actions, the volume and brightness OSD, the launcher's search field and chips, tray menus, the installer and Studio itself, which follows a change the moment you make it. Every design is drawn as a real preview of the control on cards of one size, and five **presets** at the top (Classic, Material You, Expressive, Minimal and Brutalist soft) set every component in one click, leaving your corner size, shadows, panel edges and slider handle alone. Nothing changes until you pick something: every component keeps its classic look by default, right-to-left languages are mirrored, and reduced motion turns the springs off.
- **Looks bring their own components.** Each of the six Looks now comes with fitting component designs (Pharos Ink with *Minimal*, Night Frame with *Brutalist soft*, Anfushi Wave and Montaza Crimson with *Expressive*, Qaitbay Forest with *Material You*, Corniche Dusk with the classic ones), shown on the Look as a small badge. Picking a Look applies them along with the rest of the Look; a design you choose afterwards stays yours until you pick a Look or preset again, and *Keep my component designs when changing looks* under Themes → Components keeps your own designs whatever Look you pick. Restore my look brings your designs back too.
- **Read Reddit in a panel.** The new Reddit plugin (Studio → Plugins, off until you switch it on) shows your communities, their posts and whole comment threads right from the bar: hot, new, top rated or rising, search within a community, galleries and pictures sized for the panel, comments you can fold and expand, more replies loaded in place, and a button to open a post in your browser or copy its link. Discover has a starter list of communities by topic, and you add, remove and reorder yours there. NSFW posts stay hidden and spoilers covered unless you choose otherwise, and nothing refreshes while the panel is closed. It works right away in a clearly labelled limited mode on Reddit's public feeds (one request a minute, no scores or reply threads); add a free "installed app" you create once on Reddit for full mode, and the panel walks you through it. Its token never leaves memory and renews by itself. Pick cards, compact rows or a picture-first grid from the panel's header, and add a sidebar card with a community's top posts. Type `reddit`, `subreddit` or `r/linux` in the launcher to get there.
- **Radio.** A new opt-in plugin plays internet radio: about seventy hand-checked stations on shelves for news, talk, pop, rock, jazz, classical, electronic, lo-fi, ambient, world music, Arabic, Qur'an recitation and kids, plus any station you add by its address (Mandara listens for a moment first to make sure it plays). The panel has a large now-playing card with the song title, live badge, format and buffer health, favourites you can reorder, search, a sleep timer that fades out and volume per station; the bar shows the station's art and a scrolling title, and a compact sidebar card (now playing, favourite, previous / play / next and volume) goes on any sidebar tab. Media keys, the media panel and the lock screen follow it, a dropped stream reconnects by itself, and you can search the radio-browser.info directory once you switch it on. Nothing runs until you press play. Turn it on in Studio → Plugins → Radio.
- **Sudoku and 2048, in the bar and right on your desktop.** Two new games, off until you switch them on in Studio → Plugins (or type "sudoku", "2048" or "games" in the launcher and pick *Turn on*). Play them in the bar's drop-down panel, as a card in the sidebar, or add them as a desktop widget and play right there: click the board to give it the keyboard, click anywhere else to give it back. One game is shared between the panel, the sidebar and the desktop and kept when you close it, restart the shell or log out, along with your best times and scores.
- **Sudoku** deals puzzles with exactly one solution at four levels (Easy, Medium, Hard and Expert), with pencil marks, highlights for the selected cell's row, column, box and digit, red conflicts, undo and redo, counted hints and mistakes, and a timer that only runs while the game is in sight. Play with the arrows and number keys (N for notes, H for a hint), the mouse or touch; a solved board gets a little wave of light (none with reduced motion).
- **2048** slides its tiles on the shell's springs and pops them as they merge, with a 4 × 4 board or a 3 × 3, 5 × 5 or 6 × 6 one, your score and best score, one step of undo, and the choice to keep going past 2048. Use the arrows or WASD, drag with the mouse or swipe with a finger. Studio → Plugins has each game's settings (level, highlights, timer, animations, undo, board size and accent colour), and Studio → Desktop widgets its width and style (Glass, Solid or Minimal). `mandara msg sudoku` and `mandara msg 2048` play them from a script.
- **A power menu made of cards.** Studio → Power & idle → Session menu → Style has a new **Cards** choice: lock, log out, sleep, restart, shut down and your other entries each float as their own card in the middle of the screen over the dimmed desktop, with the icon on a soft plate and the name underneath. Pick **Card layout → Row** to line them up side by side (wrapping onto a second row when there are many) or **Column** to stack them (wrapping into more columns). The cards pop in one after another, follow your card corners and style from Themes → Components, and work with the arrow keys (which move the way they point, also in right-to-left languages), Tab, Home and End, the number keys, Enter and Esc. Hold to confirm and the entry selected on open work as before, with the mouse, the keyboard or a finger on a touchscreen. Reduced motion shows them all at once, and small screens shrink the cards so they always fit.
- **Four bar styles that look nothing like the usual strip.** Studio → Bars → Presets has four new styles. **Expressive** is a tall bottom bar inside a thin frame round the whole screen, joined to a rail on the left: your tools sit on round accent buttons, widgets like the weather and the track playing on soft tonal tiles, and the launcher, clock, workspaces, sound, network and Bluetooth run down the rail on scalloped cookie badges. **Tile dock** is one floating island of large squircle tiles at the bottom, **Rail** a wide left rail of flower-shaped buttons in a screen frame, and **Segmented** drops the bar altogether for rows of connected tiles under the top edge. Each is made of settings you can keep tuning under Bars → Capsules and Spacing: items as capsules, tiles, squircles or connected groups, icon items as circles or Material 3 Expressive cookies, clovers, flowers and bursts in the accent or tertiary tone, how far items sit from the bar's edges, and a screen frame that now works round a top or bottom bar too. Panels still pour out of the new bars and morph back into their button. Picking any other preset or a Look puts back everything a style changed, and `mandara msg bar style expressive` (or `tile-dock`, `rail`, `segmented`, `none`) does the same from a script.
- **Side bars take the bar styles too.** Each side bar can now have a look of its own: pick *Expressive*, *Tile dock*, *Rail* or *Segmented* above its groups in Studio → Bars → Side bars, or with `mandara msg side-bar style right tile-dock`, and only that bar changes, so a rail of squircle tiles can sit beside a bar of connected groups. Its item style, item shape, icon shape, icon colour and inset can also be set on their own, each falling back to the shared side bar look when unset. *Shared* (or `none`) puts back exactly what a style changed, and a side bar you shaped by hand is never touched.

### Improved

- **Feeds is a real news reader now.** The panel opens as two panes: a sidebar with all your articles, the ones you saved, your folders and every feed with its unread count, and one timeline of article cards with the feed's icon and colour, how long ago each came out, an unread dot, a short excerpt and its thumbnail. Search and an **All | Unread** filter narrow it down, and the keyboard works throughout. Open an article to read a clean copy right in the panel (no scripts, frames or trackers; pictures inside articles only when you allow them), save it for later, mark it read or unread, copy its link or open it in your browser. The bar shows your unread count as a badge, a number or a dot.
- **Feeds in the sidebar.** A new Feeds card for the sidebar lists your newest unread articles, from every feed or one folder you choose, with each feed's colour, how long ago it came out and an unread dot. Click one to read it in the Feeds panel. The card uses what Feeds already fetched, so it never downloads anything on its own.
- **Adding feeds is easy.** In Studio → Plugins → Feeds → Settings, type a site's address and Mandara finds its feed for you; rename feeds, file them into folders, give them colours, reorder or remove them, import and export OPML from other readers, or pick from 26 starter feeds by topic, each checked to work today. In the launcher, searching "rss", "news" or "feeds" finds Feeds and its actions, and typing a web address offers **Subscribe in Feeds**.
- **Feeds that just work.** RSS 1.0 and 2.0, Atom and JSON Feed all read the same way, including feeds with odd encodings, stray text before the XML, HTML entities, missing or impossible dates and relative links. Downloads are compressed, follow safe redirects and remember when a feed moved; a feed that fails waits longer before trying again instead of hammering its server, and its last articles stay readable. Nothing downloads while nothing shows your feeds, unless you turn on the new background refresh (at most every 15 minutes), with optional, rate-limited notifications for new articles. Your existing feed list and read history carry over.
- **A new website.** Mandara's homepage is redesigned in the shell's own Material You language: expressive shapes, tonal surfaces and Alexandria type that breathes from hairline to black. Every screenshot now comes in a light and a dark version and follows your colour scheme, and an Auto / Light / Dark switch sits in the floating top bar. Pick a Look and the whole page takes on its palette. See the built-in surfaces side by side, flip through the four new bar styles, drag a slider through all five Studio designs, search every default shortcut, and browse the seven compositors and all 81 plugins. It works without JavaScript, follows reduced motion, and has a place ready for a short film of Mandara in motion.

### Fixed

- **Cut and squircle cards keep their corners.** With Themes → Components set to Cut or Squircle corners, cards in panels, the sidebar and Studio came out slightly rounded, because the clip that keeps their pictures and hover fills inside also trimmed the card's own outline. The outline now draws past that clip, so cut corners stay cut and squircles stay squircles, while the content inside is still clipped to them.
- **Live streams say "Live".** Internet radio and other live streams no longer show a running time and an empty progress line in the media panel, the sidebar, the now-playing card and the desktop media widget. They show "Live" instead, and nothing ticks every second while one plays.
- **Panels close in one smooth motion.** A drop-down panel folding back into the bar no longer pops a sliver of itself back out a moment after it looked closed, which made it seem to close in two steps (most noticeable with a low damping in Studio's motion settings). It now slides home and stays there, and a hidden sidebar no longer peeks back in after sliding away. Opening keeps its springy feel, and your motion speed, spring settings and reduced motion still apply.
- **Studio's mixer sets your music player's own volume.** Some players, such as Rufin, keep their own volume and put it back every time you play or pause, so a level set in Studio → Audio & media used to jump back. The row of the player the media panel follows now shows and sets that player's own volume, just like the shell's sound panel, whenever the player lets you change it. Other apps keep their usual sliders. You can also set it from a terminal with `mandara msg media volume set 40`.
- **The Mandara emblem shows on Mandara Login.** The default Mandara design hid its logo, so the phoenix only appeared in the Midnight card design. It now shows above the keyboard pill in the Mandara design too, including on login screens installed before this update (a logo you had moved keeps its place and setting). Turn it off with **Show a logo** in Studio → Login screen.
- **Jannah shows something new each time you open it.** Opening the Jannah panel or the sidebar used to bring back the same verse or hadith all day. Now every open picks a fresh one at random from the Qur'an and hadith you chose, never the one you just read or one of the last 16 you saw, and Jannah remembers them across restarts. A panel and a sidebar card open together still show the same reminder. *Next* on the reminder brings another fresh one and *Previous* goes back through the ones you saw. Each reminder shows its own number, such as #104 of 230, which stays the same for that verse or hadith. The desktop widgets keep theirs for the day (or the hour) and avoid what you saw lately, and today's step still changes once a day. The Qur'an's ayah of the day and Hadith's hadith of the day stay as they were.
- **Hold to confirm keeps holding when the mouse moves.** In the power menu, nudging the mouse even a pixel while holding Log out, Restart or Shut down used to cancel the hold, so it rarely finished with a real mouse. Now the hold lasts as long as the button stays down on that entry, and ends when you let go or slide onto another one.

### Under the hood

- **Pure Wayland, guarded.** Mandara has never needed X11, and now a test keeps it that way: the build fails if any X11 library ever slips into its dependencies. A new informational check also type-checks Mandara for FreeBSD, to show how far a port would be.

## 0.23.0 — 2026-11-09

A different shape for every character. Mandara Studio uses less memory.
Notes keep edits made in other apps. Clearer Copy feedback on the website.

### New

- **A different shape for every character.** The password field on the lock screen and on Mandara Login now shows each typed character as one of ten small, soft shapes (circles, rounded squares, triangles, diamonds, clovers and more) that pop in gently and shrink away when you delete them. Shapes never repeat side by side and never depend on what you typed, and each new attempt shuffles them. Prefer the classic look? Choose **Password symbols → Dots** in Studio → Lock appearance, or **Hide typing as → Dots** in Studio → Login screen. Reduced motion turns the animation off.

### Improved

- **Mandara Studio uses less memory.** Pages hand back their pictures when you leave them, images shrink without a full-size temporary copy, and searching, the sidebar and the Plugins page stop rebuilding text and copying plugin details on every frame. Over a tour of Studio's heaviest pages, its peak memory fell from 205 to 175 MiB, its memory after returning Home from 175 to 166 MiB, and its graphics memory from 100 to 73 MiB (release builds, median of three runs).
- **Notes keep edits made in other apps.** If another editor changes or removes a note's file while you are typing the same note in the Notes panel, Mandara no longer overwrites it. The panel keeps your text and says the note changed elsewhere, your other notes still save, and your next edit replaces the outside version on purpose, or recreates the note if its file was removed. (#111)
- **Clearer Copy feedback on the website.** Screen readers now announce "Copied" again each time you press Copy, the message clears after a few seconds, and the instructions shown when copying is blocked stay until you try again. (#111)
- **A clearer main menu.** Your name, login, uptime and version now sit on a soft dark scrim that keeps them readable on any wallpaper, light theme included. The rail no longer repeats the Studio and power buttons from the header: it holds the menu's pages, then, under a divider (and a "Panels" caption in the full rail), the panels it opens; Reload config moved to Apps & tools. Quick-toggle tiles give their detail line more room, so longer network and device names fit before they're cut off.
- **Pick how your sliders look.** The volume, brightness and mixer sliders keep their familiar look by default (the fill, a small gap, an upright handle and the rest of the track ending in a dot), and Studio → Themes has a new **Components** section where you can switch them to *Continuous* (one track with a short grip), *Pill* (a round knob that stretches into a pill while you hold it), *Wavy* (a gentle wave along the fill that flows while you drag) or *Segmented* (ten rounded steps). Every design is shown as a real slider you can drag to try before you pick it, and the slider handle setting sits right under them. Icons, right-to-left languages, muting, touch dragging and reduced motion work the same in every design.
- **Put the launcher button anywhere in the dock.** The dock's launcher button now lives among your pinned apps: drag it to the start, the middle or the end, drag it away or use its right-click menu to remove it, and bring it back with **Keep the launcher in the Dock** in the dock's right-click menu or **Add the launcher** in Studio → Dock, where it's listed and reordered with your apps. Your dock keeps its button where it was when you update (a button at the end moves just after your pinned apps).
- **Widget pictures that show the widget.** In Studio → Desktop widgets, every Desktop info picture now shows its widget filled with sample data, marked "Preview": a sample machine, a week of screen time, a day of prayer times, a GitHub year, exchange rates, AI usage and a shelf of games. No more empty boxes, lone icons or lines of grey text, and the search field fills its tile. Painting these pictures never reads your machine, your logs or the network.
- **Friendly empty desktop widgets.** When a desktop widget needs setting up or has nothing to show yet, it now says so properly: its icon in soft rings, a short title, one helpful line and, where a setting fixes it, a **Set up in Studio** button that opens that widget's settings or the plugin to switch on. GitHub contributions, exchange rates, AI usage, games, screen time and prayer times all do this, on light and dark wallpapers alike. Prayer times no longer disappears when its plugin is off, and screen time says when its plugin is off instead of showing old days.
- **A tidier machine card and screen time.** The machine card centres its logo beside the text (a screen glyph on a soft tile when there's no distribution logo), draws a smooth line under your user@host and shows your theme's colours as a row of round dots. Screen time's total is a little smaller, so the days and apps under it carry the widget.
- **Read every word of a verse or hadith.** The Jannah, Qur'an and Hadith sidebar cards, the Hadith panel's hadith of the day and Jannah's step evidence fold long text to a few lines that end on a whole word. *Read more* (or a click on the text) unfolds the card in place: it grows smoothly, the sidebar scrolls when it needs to, and *Show less* folds it back. Tab and Enter work too. *Open in the reader* opens that very item with every word, its chain of narrators and grades. A desktop widget says *Read more* when it had to shorten an item, and clicking it opens that verse or hadith in its reader instead of the panel's front page. Jannah's sidebar card now shows the same reminder as its panel.
- **Fresh reminders every time.** *Next* and *Previous* never land on the item you were just reading. Jannah's and Hadith's daily or hourly rotation keeps the last few items away from the start of each new round, Jannah's desktop widget walks its own list of items that fit instead of showing one twice, and the Jannah and Hadith readers stop at the end of a list instead of wrapping back to the first item. Jannah's reminder shows where it stands in its round, such as 12 / 230.

### Fixed

- **You can resize and move a screenshot selection.** In the screenshot tool, drag a corner or edge handle to resize the area you picked, or drag inside it to move it; only a press outside starts a new selection, and a stray click no longer throws your selection (and its annotations) away. The handles are easy to catch with the mouse or a finger, the pointer changes to show what a drag will do, and the selection stays on the screen. With "Capture on release" on, only letting go of a new selection captures; resizing or moving one never does. While an arrow, box or circle tool is active the handles hide and dragging draws, as before.
- **Touchscreen taps now work in the shell and Studio.** Tapping a bar item, a panel control or anything in Studio, including its close button, works like a click. Swiping scrolls lists and pages, and a finger on a slider drags it. Your mouse keeps working exactly as before. (#130)
- **Every launcher look tells you what you can type.** The empty search field in Classic, Grid and Beacon now lists the same prefixes, taken from your settings: `/` slash commands, `=` calculate, `!` to ask the AI Shell Agent while it's switched on, and each search provider you have on with the prefix you gave it. Beacon used to show only a generic line. Changes in Studio show up while the launcher is open.
- **The launcher follows search settings while it's open.** Turning a search provider on or off, or changing its prefix, in Studio or the config file now applies to an open launcher straight away. A Beacon mode whose provider you switch off closes back to plain search instead of staying stuck. (#111)
- **Your theme's name is translated even when typed by hand.** Studio's current-theme heading now shows the translated name when the config names a built-in theme in another spelling, such as `Rosé Pine` or `tokyo_night`. Your own themes keep the titles you gave them. (#111)
- **Drop-down panels stay open while you use them.** A click inside a bar panel or the main menu now always counts as using it, so a short focus change right after it (switching light and dark, a keyboard or mouse coming or going, the compositor rearranging its layers) no longer closes the panel under your pointer. Pressing a key while you rest on a panel no longer reads as leaving it either. Moving away, clicking outside, Escape and switching to another app still close it.
- **The machine card no longer looks broken.** Its gallery picture, and the moment before your machine had been read, showed a lone "@", a dash and "Uptime: 0 min". It now waits for the real values and leaves out anything it doesn't know yet instead of showing a zero. In demo mode it names the same made-up parts as the Resources panel, so screenshots never show your hardware.
- **No more cut words or stranded vowel marks.** Shortened Arabic and translations, in the shell and on desktop widgets, now end after a whole word, and a letter never loses its tashkeel where a line is cut. The Qur'an's desktop widget always gets the ayah of the day whole.
- **Playing or pausing no longer brings an app's old volume back.** Some music players keep their own volume and put it back on their sound every time you play or pause, so a level you set for the app in the sound panel or sidebar jumped back (from 25 % to 51 %, for example). The row of the player you control from the media panel now sets that player's own volume, the same level as the player's own slider, so it stays where you put it. Other apps, and players that don't let you change their volume, keep their usual per-app slider.
- **The password field holds still while you type.** On the lock screen every new character re-centred the whole row, so all the dots slid sideways with each key press; on Mandara Login the same happened in right-to-left languages, and long passwords hid their newest characters. Symbols now start from a fixed edge and keep their places as you type or delete, and a full field scrolls by one so the newest one stays in view, in every language and at fractional scales.

### Under the hood

- **Fewer needless rebuilds in git worktrees.** The build no longer treats every build in a linked worktree as changed, which rebuilt most of the workspace each time. It now watches the checkout's real `HEAD` and branch, so the embedded revision also follows new commits. (#111)
- **Documented helpers and test rules.** The background workers, saving and image-rendering code have fuller explanations, and the development guide describes how the desktop tests own, tear down and stop restoring their private desktop. (#111)

## 0.22.0 — 2026-11-07

Copy any panel as an image. Motion that suits you. Swipe notification
history away. More apps in your colours.

### New

- **Copy any panel as an image.** A camera beside the pin and float controls copies the visible panel straight to your clipboard and confirms with a green check. Floating panels have it too, including third-party plugins. Captures stay off the UI thread and release their working pixels when finished or cancelled.
- **Motion that suits you.** Choose a spring preset, replay a live preview, follow the desktop's reduced-motion preference, soften bounce and set transition speed separately for each shell surface. Existing tuning stays yours. (#102)
- **Swipe notification history away.** Drag a card left or right in the notification panel or sidebar to dismiss it. Vertical scrolling and small drags keep the card; Studio has an off switch and distance control. (#119)
- **More apps in your colours.** Cava, tmux, Zellij and Spicetify now have opt-in palette exports in Studio → Themes → Other apps, with generated files that preserve your own configs. (#123)

### Fixed

- **More reliable local commands.** Opening the Qur’an, Jannah or calendar opens its panel. The agent keeps alternative commands available after compilation, respects light/dark mode and explicit values, and uses FunctionGemma’s native tool-call format for arguments. Selecting an alternative compiles a fresh preview; selecting one step runs only that step.

- **Keep the main menu open while choosing a theme.** A temporary loss of layer-surface activation without another app taking focus no longer dismisses the panel under your pointer. Outside clicks, Escape and switching apps still close it. (#113)

## 0.21.0 — 2026-11-07

Your desktop, in your own words.

### New

- **Your desktop, in your own words.** Enable the AI Shell Agent in
  Studio, download its models, then type `!` in any launcher look. Review the
  exact shell actions before pressing Enter. Inference runs offline on your
  CPU, keeping inference off the UI thread so the desktop stays responsive.
  Its worker exits when finished, cancelled or closed. Studio has
  verified, resumable model downloads and a test bench that never runs commands.

## 0.20.0 — 2026-11-07

Share a complete reading card. Write on your desktop. A clearer launcher
placement map. More Qur'an reciters.

### New

- **Share a complete reading card.** Qur’an, Hadith and Jannah have an Image
  button beside text copy. It copies the whole entry with its current design,
  reference and displayed meaning, including content beyond the panel’s scroll.

### Improved

- **Write on your desktop.** Edit tasks and Markdown notes directly in their
  widgets, without opening a plugin panel. The checkbox still ticks a task;
  its words open the editor. Save failures and conflicting edits keep your
  text available, and a failed new-note write leaves no phantom note behind.
- **A clearer launcher placement map.** Studio shows the selected position
  beside a compact map, with keyboard-accessible choices and a Preview button.
- **More Qur'an reciters.** Choose Yasser Al-Dossary, Abdulrashid Sufi or
  Abdul Basit Abdul Samad in Studio. Yasser is the new default; saved
  Alafasy and Al-Ajamy choices use it without changing your settings.
  Sufi's chapter downloads show progress and keep their ayah timing for
  listening offline.

### Fixed

- **Fresh language and theme in plugin cards.** Soundscapes captions and
  progress rows follow language and colour changes without waiting for their
  underlying data to change. World Clock follows language, date-format and
  time-zone changes immediately too.
- **Less work while scrolling Launcher settings.** Studio prepares app names,
  icons and ranking data in the background and shares them between rows,
  instead of rescanning applications during scrolling. (#125)
- **Launchers follow compact bars.** Attached left and right positions align
  with the ends of a notch, micro pill or island instead of the screen corners.
  Button morphs keep that alignment and stay within the display. At a Notch
  end, the launcher and bar share one continuous outer curve.
- **Smoother after startup.** The shell leaves its executable in the kernel’s
  file cache instead of forcing it to be read from disk again during cleanup.
  It also leaves file mappings under kernel control, avoiding a race with
  temporary font and driver mappings.

### Under the hood

- **Quieter image decoding.** Clipboard previews decode one at a time and stop
  when their view closes. Clipboard and media caches request memory reclamation
  after releasing images, using the existing system allocator. Rapid track
  changes keep only the latest pending artwork request, and late results cannot
  bring back artwork or lyrics after a view closes.
- **Lighter plugin switches.** Enabling and disabling plugins no longer copies
  or retains unrelated plugin settings when other preferences change.
- **Shared theme labels.** Palette copies and color transitions share their
  name instead of allocating another copy for each frame.
- **Less temporary work.** Input regions reuse their frame buffers, network
  totals avoid temporary lists, and process sampling reuses small file buffers
  while reading CPU tables without a size limit. Plugin text and image
  conversions keep their existing storage when possible.
- **Safer tray icons.** Invalid icon dimensions are rejected before pixel-size
  arithmetic can overflow.
- **Less repeated work in plugin views.** Clipboard previews and selection share
  one layout, media seek controls keep their gesture geometry, and network
  charts read their existing history without keeping a second sample copy.
  Prayer times reuse resolved settings and keep their fixed daily timeline
  without a temporary event list. Search results keep reusable indices, and
  clipboard rows share their action state instead of rebuilding callbacks.
  Album art and sharing or dock previews consume their resized image buffers,
  and temperature rows borrow their readings and labels. Several plugin
  selectors also read text settings without making temporary string copies.
  Feeds, home controls and the faith plugins resolve their text and list settings once per
  config or language change. Daily progress snapshots also avoid repeated
  date formatting while a view animates. Keyboard badges compare borrowed
  labels, and Phone Connect filters its existing device list directly.
- **Shared font settings.** Text and clock draws reuse their empty and
  tabular-number feature lists while custom font changes stay independent.
- **Lean bar geometry.** Joined columns keep their two corner flares inline,
  and group capsules calculate their bounds without a temporary list.
- **Lighter clock and break updates.** The meeting planner keeps its drag
  geometry between frames, and break reminders follow their own effective
  settings without copying unrelated plugin preferences.
- **Background saves for notes and tasks.** File writes stay off the UI thread
  and keep their request order. Rapid task changes share a save, commands
  report disk failures, and a partly saved note can retry its filename or
  index without creating another copy. `shell state` also reports when a
  desktop editor is ready for keyboard input.
  Unreadable notes keep their original contents while other notes stay usable;
  drafts stay available for retry once the file can be read again.
- **Quieter distribution packages.** Language packs are staged separately
  from compiled binaries, avoiding a misleading packaging warning while
  keeping every language in the finished packages.
- **Safer release downloads.** The release job uses the current artifact
  download action and rejects corrupted build artifacts before signing.

## 0.19.1 — 2026-11-06

Copy installation commands. Fresh desktop pictures. Theme cards fill their
space. Keyboard navigation in Beacon.

### Improved

- **Copy installation commands.** The website and its guides offer a Copy
  button beside code examples, with keyboard access and clear feedback when
  copying succeeds or the browser blocks it.

- **Fresh desktop pictures.** The README keeps its familiar widgets with
  the repaired sticky notes on a new wallpaper. Its banner now says twenty
  languages, matching the available language packs.

### Fixed

- **Theme cards fill their space.** Main menu → Look → Themes uses the
  available grid height, and built-in names follow your language in the
  menu and Studio. Custom theme names stay as you wrote them.

- **Keyboard navigation in Beacon.** Its search and mode buttons are reachable
  with Tab and Shift+Tab, with visible focus and Enter or Space to select
  a mode or app category. (#120)

### Under the hood

- **Cleaner portable builds.** Linker tuning checks for support, avoiding
  ignored-option warnings with other linkers.
  CI and release uploads use the current artifact action to avoid its older
  runtime deprecations.

- **Reliable integration tests.** The private KeePassXC server listens before
  client requests arrive, and its waits have a deadline, preventing a CI hang.

- **Clearer helper contracts.** Internal documentation explains policy cache
  limits, view lifetimes, Studio routing and native output sizing. (#111)
  Performance figures now distinguish settled memory from startup peaks
  and describe the measured release setup.

## 0.19.0 — 2026-11-06

Bars and sidebars share one focused settings page, with clearer installation
steps and less repeated work behind the desktop.

### Improved

- **A clearer launcher icon.** The phoenix fills more of its button, and
  its icon chooser includes thirteen distinct colour SVG alternatives.
  Icons decode at their drawn size.

- **Bars in Studio.** Bar layouts, side bars, sidebar cards, panels and
  edge actions have their own tabs on one page. Existing settings and
  Studio shortcuts keep working, and translated directions use the tab labels.

### Fixed

- **Video wallpapers reach every edge.** They fill the screen at fractional
  display scales, including the solid color around centered and fitted clips.

- **Store checks can recover from a busy refresh.** A lock timeout reuses
  the last valid policy within its existing age limits, preserving blocked
  entries without starting another refresh. (#111)

- **Script fonts stay readable.** Hindi and Marathi text can use their
  selected script font directly, while primary font validation still
  protects text measurements.

- **Installer retries are clearer.** Numbered stages confirm the release
  signature and archive checksum, completed downloads show their sizes,
  and exhausted signature-download retries stop before fetching the archive.
  Manually downloaded binaries also stop when verification is unavailable,
  unless you explicitly choose `--no-verify`. (#115)

- **No bright wallpaper corners beside the Notch bar.** The power menu
  and attached launcher dim the wallpaper around the bar’s actual shape. (#114)

### Under the hood

- **Temporary folders can use symbolic links.** Resource tests accept
  folders reached through a symbolic link. (#111)

- **Reuse plugin views.** Theme and geometry edits keep the bar and sidebar’s
  live plugin slots.
  Wallpaper scheme previews cache their five displayed colors and reuse
  them when you return to a seed or mode.

- **Less background work in the dock.** It checks window geometry only for
  Smart hiding and keeps its slots cached across unrelated service updates.
  Media position updates and screen-time readouts avoid copying retained
  track data and history.
  Switching Feeds, Home Assistant or Phone Connect off releases their
  cached snapshots, including while an older request finishes.

- **Shared OCR dependencies.** Text recognition shares newer geometry,
  random-number and iterator libraries with the rest of the shell.
  Compatible dependency updates also cover configuration parsing, downloads,
  archives and background tasks.

## 0.18.0 — 2026-11-05

Easier sound switching, clearer menu cards, and fixes for notification focus
and compositor previews.

### New

- **Mandara speaks Portuguese, Marathi, Vietnamese, Telugu and Swahili.**
  Choose yours in Studio → General → Language, or follow the system
  language. Translations ship as separate language packs.

- **Choose speakers and microphones where you adjust volume.** Click the
  current device in Sound or the sidebar to pick another one. The lists use
  your labels and hidden-device choices and follow devices as they connect
  and disconnect. (#109)

### Improved

- **Plugin updates stay focused.** CI status and connected tools keep their
  cached views when unrelated services change. Closed panels stop their
  refresh ticks, and CI's running indicator respects reduced motion.

- **Widget previews show the real layout.** Jannah, Hadith and Qur’an cards
  use clearly marked examples instead of generic fallback icons.

- **Language packs cover the login screen too.** All twenty interface
  languages use separate packs, including the greeter’s own wording.

- **Community store moderation stays current.** Account and plugin rules can
  hide listings or block installs and updates without a Mandara release.
  Direct installs follow the same rules; plugins already installed keep
  running.

- **Theme cards show the theme.** Looks → Themes uses compact material
  previews, clearer names and a selected marker, with visible keyboard focus.
  User themes load in the background while the menu is open.

- **Home cards follow your menu decoration choices.** Clock, media, volume
  and quick toggles share the patterns, surfaces and shadows used by Apps &
  tools. Active switches keep their on/off highlight.

### Fixed

- **Restart keeps your latest preferences.** Pending edits are saved before
  restarting, manual light or dark overrides survive automatic-theme
  restarts, and invalid configuration files are protected from replacement.

- **Video wallpaper keeps its margins.** Playback retains the chosen fill
  around contained or centered pictures while overview roots stay transparent.

- **Studio leaves finished pages alone.** Late wallpaper and generator
  previews cannot restore released images or queue hidden work. Home and
  Performance sampling follows navigation and window visibility.

- **Community search stays on your query.** Reopening the store keeps the
  search shown in its field while checking the latest moderation rules.

- **A notification can bring its app forward.** Clicking a notification can
  focus its existing window even without a sender-provided click action.
  Advertised actions still open their own content, and app lookup avoids
  ambiguous matches and duplicate launches. (#107)

- **Keep Umbriel's overview clear.** The wallpaper layer no longer contributes
  a redundant solid rectangle to workspace previews. Desktop wallpaper and
  transitions keep using their existing buffers. (#110)

- **Quieter popup teardown.** Closing windows stop requesting frames, and
  notification popups use your configured panel font. Hyprland keeps a valid
  client snapshot if only the optional monitor lookup fails. (#111)

- **Prepare wallpapers safely on several displays.** Concurrent outputs use
  separate temporary files when preparing the same cached wallpaper.

### Under the hood

- Changed helpers and regression tests document their ownership, validation
  and teardown boundaries.

## 0.17.0 — 2026-11-05

Four connected tools, more desktop styles, and public widgets for login and
lock screens, with clearer previews and setup checks.

### New

- **Ten more ways to dress your desktop.** Add word, split-flap, glass-tube
  and binary clocks; date tickets, perpetual cards and a moon calendar;
  weather ribbons, thermometers and a humidity rose. They belong to the
  existing widget families, so Mandara still ships 77 first-party plugins.
  Word clocks use natural Turkish time phrases.

- **Put widgets on your sign-in screens.** Login screen → Layout and Lock
  appearance have a widget gallery, a copy-from-desktop option and placement
  controls. Both start empty. Only public, passive kinds are offered;
  weather needs a separately chosen public location. Plasma keeps its own
  secure locker, with a clear explanation in Studio. World clocks have
  public default cities; copied decoration text remains public; copied
  countdowns leave private desktop titles and dates behind. Embedded and
  full-screen previews stay offline. Forecast requests start only for
  widgets that actually display weather; palette labels follow each widget’s
  chosen language. Lock widgets appear promptly when background painting
  finishes, even after the entrance animation settles.

- **Four optional connected tools.** Translator, Phone Connect, Feeds and
  Home Assistant are first-party plugins. Translate when you ask, keep up
  with subscriptions, reach your paired phone and control your home from
  native panels. Mandara now ships 77 first-party plugins, each with its own
  artwork. Feeds ask for the final address when a server redirects; remote
  API keys use HTTPS. Key settings recheck the keyring when reopened and
  stop reading on close. Home Assistant favourites load individually and
  skip removed entities without hiding connection failures. Replacement keys
  stay saved when settings are closed and reopened during a write.

### Improved

- **Find missing icon themes.** Maintenance reports missing icon themes and
  opens Themes so you can choose a replacement without resetting your
  selection. (#87)

- **The project, a click away.** Studio’s About header has playful GitHub
  and Discord links that move gently on hover and respect reduced motion.

### Fixed

- **Switch to the window you picked.** Alt+Tab hands focus back after its
  overlay closes. Program keybindings also accept `exec`, and Hyprland
  instructions use its current Lua commands. (#105)

- **Capture the display you are using.** Screenshots and window or region
  selection follow the focused output, including monitors to the left of the
  rest of the layout. Frozen frames stay on the display they came from. (#106)

- **Icons that say what they do.** Quotes, wallpaper tools, widget menus and
  settings use symbols for their purpose. Sparkles are reserved for AI;
  procedural artwork uses flowing contours and a paint drop.

- **Tell centered bar presets apart.** The Micro pill and Dynamic island
  thumbnails use the bar’s real compact geometry and show their different
  item arrangements. (#103)

- **Sharper widget previews.** Calendar, sky and visualizer pictures fill
  their cards and follow display scaling. Media styles have labelled sample
  previews instead of empty tiles, in light and dark themes. Toggle and
  slider examples and current palette colours fill their tiles too. (#101)

- **Keep the login preview current.** The login designer keeps clocks and
  public widgets current while its preview is visible, including across
  midnight. Digit rolls finish smoothly, and enabling seconds takes effect
  without waiting for the next minute.

- **Dry runs stay compact.** The installer keeps its one-line heading on an
  interactive dry run and leaves the setup menu closed. (#66)

- **Keep CPU groups within the whole machine.** Process hunter and Resources
  cap grouped totals at 100%; hot-process highlighting follows the sampler’s
  host CPU count. Includes Hedayatbakhshi’s follow-ups. (#68)

- **Fast clipboard paging keeps up.** A quick wheel movement turns all
  requested pages and keeps the leftover distance for the next movement.
  Builds on Hedayatbakhshi’s keyboard navigation. (#70)

- **A quieter website in dark mode.** The compositor section and expanded
  questions follow the page’s theme with a subtle surface accent, readable
  links and visible keyboard focus.

- **Keep desktop forecasts live.** With weather enabled, a desktop weather
  widget keeps the forecast service running without a bar or sidebar item.
  New weather-card labels follow the widget’s reading direction. Daily
  ranges follow the forecast location’s current date, even when a refresh
  fails overnight.

- **Smoother battery rings.** The Power panel’s charge arc and round marker
  keep their smooth edges at normal and fractional display scales. (#104)

### Under the hood

- Snipping, eyedropper and login widget images keep one CPU pixel buffer
  after painting. GPU uploads avoid another image copy, and native builds
  leave out unused browser shader translation.

- Clipboard history shares its text between the service, panels and launcher.
  Window previews move their captured pixels directly to the renderer, and
  closing a window releases its preview without reopening the switcher.

## 0.16.0 — 2026-11-05

Put the power menu where you want it, plus a round of fixes for Sway, the
installer, display reconnection and native KWin support.

### New

- **Choose which screen corners are rounded.** Each corner can be switched
  off separately, and adjacent displays can keep their shared corners clear.
  Find these controls in Studio → Sidebars & hover → Screen corners. (#73)

- **Keep dock bounces for music time.** Studio → Dock → Behaviour has an
  optional **Bounce only while music plays** setting for launch and
  attention animations. Paused or stopped playback leaves them still. (#82)

- **Save a setup for just your bar.** Profiles & backup now offers a
  **Bar** scope, and the bar presets include a system-monitor arrangement.
  Applying a bar preset keeps your own items unless you explicitly choose
  **Replace bar items**. Desktop widgets stay as you left them. (#73, #81)

- **Capture all your displays at once.** The screenshot panel's
  **All displays** action saves or copies the whole desktop in one image,
  respecting monitor positions and different scales. The same action is
  available as `mandara msg screenshot all`. (#79)

- **The installer opens on a setup screen.** `mandara install` now starts
  with the MANDARA wordmark and an arrow-key menu: pick the compositor to
  integrate with (the list starts on one you already have; left alone, the
  row stays on *detect automatically* and `setup` picks what's running),
  switch autostart and Mandara Login on or off, then choose Install. A
  choice you pass as a flag is left out of the menu, and `--yes`,
  `--dry-run` or a run without a terminal behave as before, with the
  one-line title. Canceling either menu leaves the installation untouched.
  Thanks to @Hedayatbakhshi. (#66)

- **Mandara now runs on Plasma Wayland with a native KWin driver** (#45,
  #50). The bar follows virtual desktops and windows, and the dock and
  switcher control windows through Plasma’s own protocols. Clipboard history
  also works through the shared data-control protocol. Setup can add
  Mandara’s startup entry without changing KWin’s settings. Studio explains
  which settings stay in Plasma System Settings, and lock requests use
  Plasma’s secure locker.

- **Choose where the power menu opens.** Studio → Power & idle → Session
  menu → *Position* puts the edge dock on the left or right side, or at the
  top or bottom center. At the top it hangs from the bar as one piece with
  it, curves and all, just like the drop-down panels; next to a floating
  bar it opens as a card, and if the bar is on another edge it hangs from
  the screen edge (the preview tells you which). The default stays the side
  opposite the sidebar. (#57)

### Improved

- **The clipboard answers the keyboard and the wheel.** Arrow Up and Down
  move through the list and turn the page when they reach its end, Enter
  copies the entry under them (or pastes it, where the panel is set to
  paste), and the wheel now turns pages instead of doing nothing. Search
  keeps its own keyboard focus, hidden entries cannot stay selected, and
  a change in scroll direction discards the old wheel distance.
  Thanks to @Hedayatbakhshi. (#70)

- **A new home for Mandara.** The website has interactive Look previews,
  a tour of Studio and desktop widgets, and a clearer installation guide.
  It follows your light or dark theme, respects reduced motion, and keeps
  keyboard focus visible when a question is open.

- **A shorter, friendlier first install.** The new download command shows
  the phoenix and real download progress, picks the right Linux build,
  verifies the signed archive before opening the installer, and passes your
  configuration options through unchanged. Interrupted downloads report a
  failure, package-manager questions can read your terminal normally, and
  relative installation paths stay relative to where you ran the command.
  Downloads stay on HTTPS, temporary files are removed even after a failure,
  and the verified installer uses your cache when `/tmp` blocks programs.
  Its translated hints follow your terminal language, including in help.

- **The installer can start before keyboard libraries are installed.**
  Keyboard support loads when it is first used, so a fresh Linux system
  can run the installer and let it install the packages it needs.
  With `--no-deps`, shortcut checks explain which library is missing and
  leave configuration alone.

- **A lighter first test build** (#64). Tests no longer inherit the
  interactive shell’s dependency optimization or keep incremental caches.
  The development guide explains focused checks, timing reports and optional
  local linkers; the full workspace checks still run in CI.
  CI's build and test steps now share that profile instead of compiling
  the dependency tree twice with different optimization settings.

- **Guides that match today's shell.** The docs show the power menu at the
  top centre and at the side, each Look's picture follows your page's light
  or dark theme, and old panel captures that no longer looked like Mandara
  are gone.

### Fixed

- A bar preset stays selected after you apply its style while keeping your
  own items. Manual layout or item changes clear that selection. (#81)

- Installation finishes with translated first steps in every language.

- Installing or removing an application updates its dock pin and icon
  without a restart; missing saved pins stay hidden.

- Resetting a page keeps removed plugins out of its layout until you
  restore them.

- **KWin setup explains availability failures.** Only installed KWin
  appears in the picker. Failed probes keep their actual cause in setup
  and Studio, without treating them as configuration or shortcut errors.

- The download command preserves the installer's normal file permissions.
  Unnamed displays retain their logical size alongside named monitors, and
  Hyprland refreshes window state as soon as its event connection opens.

- **Reach clipboard matches after searching.** Tab moves from the search
  field to the results; arrows select and Enter uses the selected copy.
  Editing the search or a collection name keeps its own keyboard input.

- **Studio has one set of window buttons.** Its title bar now requests
  client decorations and yields to compositor-provided controls when
  those are required. (#89)

- **Reset-page summaries count custom arrangements too.** Restored bar
  items, side-bar groups, dock pins and stacks, and sidebar tabs no longer
  appear as “All defaults” when they differ from the defaults. Resetting
  their page restores those lists too. (#88)

- **The dock skips pinned apps that are not installed.** Their pins stay
  saved and return when the app is available; a running window still
  appears even when it has no launcher entry. (#73)

- **Frame timing stops showing an old interaction as a live frame rate.**
  Idle redraw history no longer produces a current cadence, and Studio
  labels the measurements as CPU view builds and redraw intervals. The
  dock's separate view contributes its own animation samples too. (#84)

- **Tailscale detection handles a shorter desktop PATH.** Mandara also
  checks common package locations and distinguishes a broken executable
  from a missing installation. The missing-package panel links to its
  official Linux download instructions. (#73)

- **Icons follow Plasma's selected theme too.** When no theme is chosen
  in Studio, Mandara reads Plasma's icon preference as well as GTK's. (#73)

- **Screenshots use KWin's own capture service on Plasma**, including
  monitor names, cursor choice and full-resolution pixels. (#78)

- **External brightness setup remembers the next boot.** Working I²C
  access no longer skips the installer's offer to load its module at
  startup, and a failed module load is reported. (#77)

- **The bar picker only offers things it can draw.** Desktop widget
  families and background tools stay in their own galleries instead of
  being added to the bar as invisible items. (#73)

- The Bengali input-seat hint and Persian login-screen choice are clearer.

- **Recover even without keyboard libraries.** Restoring a backup works
  without libxkbcommon and leaves the restored files in place. Shortcut
  checks explain a missing library before changing anything, without
  offering to retire conflicts that could not be checked.

- Display changes recover even when both geometry queries fail. A stale
  monitor list cannot give a new display another monitor’s name or dimensions.

- **The process table counts the whole machine.** A busy build used to
  read "405.5%" for `rustc`, because the list measured each process
  against a single core while the Resources panel measured all of them.
  Both now show a share of your whole machine, so no row goes past 100%,
  and the *hot* colour still starts at the same amount of work as before,
  including when Mandara runs with a CPU quota or affinity limit or CPUs
  are brought online or taken offline.
  Thanks to @Hedayatbakhshi. (#68)

- **First-install instructions account for your current terminal** (#72).
  If you added Mandara to PATH, the installer asks you to open a new
  terminal before using its commands. It also points to Studio in your
  application menu. Plasma Login Manager is recognised when switching to
  Mandara Login.

- **The website header stays readable in both themes.** The page and its
  transparent banner now follow the same theme, and the browser tab shows
  Mandara’s phoenix. Code examples keep their syntax colours with readable
  contrast in light and dark mode.

- **A slow compositor reply no longer holds up the first frame.** Initial
  workspace and window queries run in the background before the shell
  follows the live event stream.

- **Locking from a hot corner keeps the shell responsive.** Waiting for
  the secure lock screen now happens in the background.

- **Tape stays attached to notes.** The notes desktop widget uses the same
  corner strips as the to-do card, anchored to its visible paper. A header
  or extra frame padding no longer leaves the strips floating above it.

- **Source installs check the Rust version the dependencies actually need.**
  An older toolchain is updated before the build instead of failing partway
  through compiling the WebAssembly runtime.

- **The bar and dock come back when a display reconnects** (#63). Switching
  a monitor between computers, unplugging it or changing its resolution no
  longer leaves that screen without its shell. Other displays keep their
  surfaces, and your display assignments stay as you set them. A temporarily
  unavailable display query is retried without replacing working surfaces.
  If the compositor still omits a connected output, its last known logical
  size stays in use until a complete update arrives.
- **Installing again keeps your shell profiles safe** (#49). A leftover
  installer comment no longer removes the next setting. Profile updates
  preserve symlinks and permissions, and a failed write leaves the original
  intact. Changing the installation folder also refreshes old PATH entries
  when the new folder is already on PATH.
- **Named Sway workspaces work with automatic bar hiding and the window
  switcher** (#49). Includes can mix literal and wildcard characters, and
  shortcut conflicts use the variable value at the shortcut's own line.

- **Bar panels no longer hide behind the sidebar** (#62). With the sidebar
  open, a panel such as Power or Weather used to open partly underneath it,
  so the sidebar's cards looked washed out over the panel. The panel now
  moves aside and opens next to the sidebar. On a screen too narrow for
  both, it opens on top of the sidebar, fully opaque.

- **Empty panels look right again** (#61). In short panels such as Wi-Fi's
  *No networks found* and Bluetooth's *Bluetooth is off*, the icon sat high
  in its round badge and the badge ran into the title. The badge now shrinks
  to fit, with its icon centred.

- **The installer's PATH lines survive unusual folder names.** A home
  folder with spaces, quotes or a `$` in its name now ends up on your PATH
  as it is, in bash, zsh and fish alike, and installing again to another
  folder replaces the old line instead of keeping it. (#49)
- **Pressing Ctrl-D at an installer question means No.** Enter still picks
  the suggested answer, but a closed or failing terminal no longer says yes
  for you. (#49)
- **The launcher no longer vanishes when reopened quickly.** Closing it
  before it had fully appeared and opening it again right away could make
  it close itself two seconds later. (#49)
- **Sway: every workspace is reachable.** A workspace named with quotes now
  gets the right command, a named workspace such as `web` no longer blocks
  a numbered one that doesn't exist yet, and its id no longer changes when
  other workspaces come and go. (#49)
- **Sway: your config is read the way Sway reads it.** Includes with a
  wildcard in a folder (`conf.d/*/keys.conf`) or several files on one line
  are followed, a `set $mod` you change later counts with its new value, and
  a line that merely mentions `[ERROR]` (say, in a notification) is no
  longer taken for an error. (#49)
- **The shortcuts list keeps whole workspace names.** A Sway bind to
  `workspace "dev ops"` now reads "Go to workspace dev ops", and River binds
  with `-layout` show the right action. (#49)
- **The NixOS setup message speaks your language.** When your compositor
  config comes from Nix, the explanation of what to add is translated into
  all 14 languages. (#49)

### Under the hood

- Release jobs keep GitHub write credentials out of dependency builds and
  use them only for publishing and pushing release metadata.

- **Release builds use an immutable checkout action.** CI and packaging
  share the same verified action commit. Setup's availability tests also
  find their fixture programs through PATH, including on NixOS.

- **Build cleanup releases its locks promptly**, even when another tool
  starts at the same moment, so unused build caches can be removed reliably.

- **ARM builds avoid an unsupported linker option.** Packed relocations
  are requested only on architectures GNU ld supports, keeping ARM build
  output clear of the ignored-option warning.

- **Build checks use the current GitHub Actions runtime.** Checkout no
  longer reports the retired Node runtime during tests and releases.

- **Clearer docs for NixOS, River and Sway.** The README says NixOS users
  update through their flake, the install guide notes that River has no
  include line or checker, and the Studio guide's Sway notes are more
  precise. The flake's Home Manager check now runs as pure Nix assertions,
  and the screenshot setup notes regenerate their wallpapers reliably. (#49)

## 0.15.0 — 2026-11-03

Fresh screenshots everywhere. Cleaner main menu tiles.

### Improved

- **Cleaner main menu tiles.** The shortcut tiles are now flat by default,
  and every tile wears a faint geometric pattern of its own: a grid for the
  launcher, rising hills for wallpapers, a honeycomb for Studio and more.
  The Kufic calligraphy is still there if you liked it: turn on Studio →
  Bar → Main menu → *Kufic calligraphy*. Raised 3D and glass tiles are a
  choice away under *Tile surface*.

- **Fresh screenshots.** Most screenshots in the README and the guides
  were shot again, each on its own wallpaper, so they no longer blur together and the
  text is easy to read. The six Looks now sit in a neat grid in dark or light
  mode to match your page, Mandara Login shows both of its designs (Mandara
  and Midnight card) on bolder backdrops, and the sky widgets come together as
  one golden-hour sky dashboard.

## 0.14.0 — 2026-11-03

A Mandara Discord. Mandara on NixOS. Mandara now runs on Sway. Mandara now
runs on River Classic.

### New

- **A Mandara Discord.** Share your setup, ask for help and suggest ideas
  at [discord.gg/kPBaS2reQ3](https://discord.gg/kPBaS2reQ3). The link is
  also on the README.

- **Mandara on NixOS.** Mandara is now a Nix flake: try it with
  `nix run github:theHamdiz/mandara`, install it with
  `nix profile install`, or add it to your system flake and turn it on
  with `programs.mandara.enable = true;`. The NixOS module sets up what
  the installer does on other distributions (the lock screen's PAM
  service, polkit, desktop portals, fonts and the services Studio talks
  to), and `programs.mandara.greeter.enable` makes Mandara Login your
  login screen. A Home Manager module manages your settings and can start
  Mandara as a user service. Nix keeps Mandara updated, so Studio's
  updater steps aside and says so. See the
  [install guide](https://github.com/theHamdiz/mandara/blob/main/docs/install.md#nixos).
  Thanks for asking! ([#39](https://github.com/theHamdiz/mandara/issues/39))
- **Mandara now runs on Sway.** The bar shows each screen's workspaces
  (which are in use, which needs you, which is showing), the windows on
  them and the layout of the focused workspace, plus a badge while you're
  in a binding mode such as resize; clicking switches workspaces and
  moves windows. `mandara setup` adds one `include` line to the end of
  your sway config (starting your own copy of the system config if you
  have none) and keeps Mandara's colours, gaps, window rules, input,
  display and key settings in their own file. Where sway is installed,
  every line is checked with `sway --validate` first and a change sway
  rejects is rolled back; the Config doctor reads sway's own verdict on
  your config, and moving over from swaybar or swaybg is part of the
  usual takeover (#33).
- **Mandara now runs on River Classic.** River's tags work like MangoWM's:
  click to show one, right-click to add it to the view, middle-click to
  put the focused window on it too, with the tags in use and the urgent
  ones marked and the current mode shown. River's config is your own
  `init` program, so Mandara never touches it: it sends River its border
  colours, window rules, keyboard, mouse, touchpad and cursor settings and
  its keys over River's own protocol whenever the shell starts or a
  setting changes, leaving the keys your `init` maps alone. Add one line
  to `init` to start Mandara with River (Studio and the Config doctor show
  it). This is for River 0.3 (`river-classic`); River 0.4 moved window
  management out of River, and the Config doctor explains that if it finds
  it (#34).
- **A main menu rail with names.** Studio → Bar → Main menu → **Rail** now
  offers **Full**: every page and shortcut in the main menu's side rail
  shows its name beside its icon, and the open page is filled in the
  accent colour; the menu grows a little so the cards keep their size.
  **Compact**, the icon-only rail you know, stays the default.
  Contributed by Hedayatbakhshi (#41).
- **The installer can install your compositor.** When none of MangoWM,
  Niri, Hyprland or Umbriel is installed yet, `mandara install` lists the
  ones your distribution's own repositories carry and asks which one you'd
  like (it never adds a repository), installs it with its screen-sharing
  portal and hooks Mandara into it. Or name one: `mandara install
  --compositor niri` installs Niri first when it's missing. Thanks for the
  idea in #45.

### Improved

- **Ready for 1000 Hz displays.** A typical frame builds in 0.1 ms, and
  95% of frames finish inside the 1 ms a 1000 Hz display allows. The
  numbers and how to check them on your machine are in the performance
  docs.

- **A smaller Mandara.** The translations for all fifteen languages used
  to be built into Mandara itself. They now live in language packs next to
  it, so the program is 9.2 MB smaller (169 MB → 159 MB), which also makes
  this update's patch smaller. Packages and the release tarballs still
  include every language (the tarball stays about the same size, 69 →
  71 MB), so nothing changes when you install, and a language added later
  is a download of about 300 KB.
- **Languages download when you pick them.** Choose a language in Studio
  (or for the login screen, or as a plugin's own language) and Mandara
  fetches its pack if it's missing, checked against the release's
  signature, then switches over. The language's own card fills up as the
  download comes in ("Downloading Arabic… 180 KB"), from the right in
  right-to-left languages; it turns green with a check when it's done, or
  red with the reason and **Retry** if it can't finish (offline mode, no
  network), keeping everything in English, laid out left to right,
  meanwhile. The language panel in the bar does the same. Each pack
  belongs to exactly the version you run, and every update brings the new
  version's packs for the languages you use before it restarts the shell.
- **Update now shows the update as it happens.** In Studio → About, the
  update card fills with the real download (the patch or the full
  download), stays full while the update is applied and checked, then
  turns green with a check before the shell restarts, or red with the
  reason if it didn't install. With Reduce motion on, it changes without
  animation.
- **Switching languages is instant.** A language pack is read in place
  rather than parsed, so switching takes under a millisecond instead of
  about 5 ms, looking up a word is a little faster, and the shell uses
  about 2 MB less memory in another language.
- **Updates say how much smaller (or bigger) the new version is.** Studio
  → About and `mandara update` now show the size change next to the
  download size, for example "The new version is 9.2 MB smaller".
- **Long lists of choices line up neatly.** When a choice in Studio has
  more options than fit on one line (a plugin's language with sixteen
  languages, a hot corner's actions, a desktop widget's shapes, the login
  screen's languages), it no longer leaves one or two stragglers alone on
  a second line. The options now sit in tidy, equal rows of equal-width
  buttons that line up in columns, with a shorter last row centred under
  the others, and in Arabic and other right-to-left languages the first
  option starts on the right. Options that can't be picked right now,
  such as the screen recorder's, stay greyed out with the reason
  underneath. Short choices that fit on one line look exactly as before.
- **The main menu's shortcut tiles have character now.** Every tile on the
  Apps & tools, Look and Session pages wears its own faint ornament in its
  own shade of your theme's accent: the apps and tools get a word in
  Fatimid Kufic calligraphy (انطلق on the launcher, المندرة on Studio,
  لقطة on the screenshot tool…), and the look and session controls get
  Alexandrian geometry, from a mashrabiya screen on Lock and Corniche
  waves on Sleep to the Pharos sweeping its beams on Reload. They're
  engraved into the tile like etched glass, deepen gently under the
  pointer, keep every label at full readable contrast in light and dark
  themes, and follow right-to-left layouts. Studio → Bar → Main menu
  lets you make them yours: turn *Tile patterns* off for plain tiles, pick
  a *Tile surface* (Flat, 3D or see-through Glass) and give the tiles a
  *Tile shadow*.

### Fixed

- **The power menu no longer freezes a second display**: opened on a
  display of another size than your first one (by the right screen edge
  or the bar's Sessions button), the power menu waited for the wrong size,
  never appeared, and kept the keyboard and mouse, so the dock, launcher
  and bar stopped answering until you restarted the compositor. It now
  opens at the size of the display you're on. As a safety net, the
  launcher, power menu, wallpaper picker and password prompts now draw
  within a few frames whatever size they get, and one that still can't
  draw closes itself after two seconds and hands your keyboard and mouse
  back. Thanks for reporting it in #55.

- **Profiles & backup is smooth again**: the page used to re-check every
  setting against a freshly built default configuration each time it was
  drawn, so scrolling and hovering over it stuttered. That check now takes
  a fraction of a millisecond, and every edit you make in Studio is
  recorded for Undo much faster too. Thanks for reporting it in #51.

- **Mandara is on your PATH right after installing**: when `~/.local/bin`
  isn't on your PATH, the installer now offers to add it to your shell
  profiles (bash, zsh and fish) instead of only warning, so `mandara` works
  in the next terminal you open.

- **A mistyped compositor name no longer edits the wrong config**:
  `mandara msg compositor install-include` now stops on an unknown name
  instead of adding the include line to the running compositor's file.
  Closing the installer's prompt also counts as no answer.

- **Installing on a system whose package databases were never synced
  works**: instead of failing with "target not found" for every package,
  the installer notices the missing databases and, after asking, updates
  them the right way for your distribution (on Arch and CachyOS a full
  `sudo pacman -Syu`, never a partial upgrade; on Debian and Ubuntu
  `apt-get update`), then installs. Say no and it tells you what to run.
  Thanks for reporting it in #45.

### Under the hood

- **A leaner build.** Mandara no longer builds image formats it never
  opens (EXR, HDR, DDS, QOI, TGA, farbfeld, and an AVIF encoder nothing
  used), an unused date library and a second copy of a small folder
  helper: 18 fewer crates go into the shell. The `mandara` binary is
  3.1 MiB smaller (160.8 → 157.7 MiB), the release download 1.3 MiB
  smaller (66.2 → 65.0 MiB), and a clean release build took 1,037 s
  instead of 1,084 s on the same machine. Every image Mandara shows
  (PNG, JPEG, WebP, GIF, BMP, SVG, and TIFF, ICO and PNM previews) still
  opens.

## 0.13.0 — 2026-11-03

Mandara Studio wears the phoenix.

### Improved

- **Mandara Studio wears the phoenix.** Studio's app icon in your
  launcher, dock and app menus is now the new phoenix logo instead of the
  old shoreline mark. Installs that update themselves pick it up the next
  time the shell starts.

## 0.12.0 — 2026-11-03

A much better screen recorder.

### New

- **A much better screen recorder.** Recording now uses GPU Screen
  Recorder or wf-recorder when you have one installed (falling back to
  Mandara's own encoder), so you get MP4 and MKV files, H.264, HEVC or
  AV1, up to 120 fps and a resolution and quality of your choice, and
  sound too: turn on system sound, your microphone or both in Studio →
  Plugins → Screenshot (Mandara's own encoder records video only). Record
  the whole screen, a display you pick, an area or the focused window, with
  an optional countdown. While recording, the bar shows the time: click it
  to stop, right-click it to pause, resume or mute your microphone. The
  screenshot panel lists your recent recordings to play, show in the folder
  or move to the Trash. Studio → Plugins → Screenshot shows which recorders
  are installed and greys out what the one in use can't do, with the
  reason. Every action is a command you can put on a key, such as
  `record toggle` and `record pause-toggle`.

## 0.11.0 — 2026-11-03

A Modern style for the Power panel. The battery breathes while it charges.
No more CPU driver names in the Power panel.

### New

- **A Modern style for the Power panel.** Pick it in Studio → Power &
  idle (*Power panel style*) and the battery leads: a large charge ring
  with the percentage and its state inside, the time left right under it,
  health, capacity and chemistry at a glance, and a smooth graph of the
  last hours of charge. The power profiles become one simple Power saver /
  Balanced / Performance switch showing only the profiles your computer
  has, and the charge limit is a single switch that says when charging
  stops and resumes (shown only where it can really be changed). Voltage,
  cycles, temperature and the CPU driver wait in a *Details* section that
  stays folded until you open it. The panel you know stays the default,
  as the Classic style. The design follows a suggestion in #26.
- **The battery breathes while it charges.** Plug in and the battery in
  the bar gently pulses until it stops charging, so you can tell at a
  glance that power is going in. It stays still with Reduce motion on, and
  you can turn it off in Studio → Power & idle (*Pulse the battery while
  charging*).

### Improved

- **No more CPU driver names in the Power panel.** The Power panel keeps
  its look, but no longer shows the CPU driver (`intel_pstate` and
  friends) in its header or under each power profile; each profile keeps
  its short description.

## 0.10.2 — 2026-11-03

Notifications joined to the bar, on more setups. No notification is cut
off on a short screen. Studio shows what's saved, even when it can't
apply. Better translations.

### Fixed

- **Notifications joined to the bar, on more setups.** With a bottom dock
  on one display only, bottom notifications on another display now join
  the bar there instead of staying floating cards (Studio no longer locks
  *Join the bar* for them). Joined notifications also open on the display
  whose bar they're shaped for, rather than sometimes taking one
  display's shape on another. And on a narrow screen under a wide notch,
  notifications stay as floating cards instead of squeezing into a
  sliver.
- **No notification is cut off on a short screen.** When a screen is too
  short for as many notifications as you asked to see at once, Mandara
  shows the ones that fit and the rest wait their turn; before, the last
  ones could hang off the edge and time out unseen.
- **Studio shows what's saved, even when it can't apply.** A switch that
  doesn't work with your current setup (like *Join the bar* under a
  floating bar) used to show as off although it was still on. It now
  shows its saved state, dimmed, and you can still turn it off.
- **Better translations.** In the bar designer, Russian *Move up* and
  *Move down* now read as actions, and the presets' description is a
  full sentence in Hindi, Urdu and Turkish. The Bengali note about the
  dock and notifications reads more naturally.

### Under the hood

- **Small wallpaper and font tidy-ups.** A tiled wallpaper in grayscale or
  16-bit colour is converted once instead of once per tile, scaling a
  whole picture in those formats skips a needless copy, and the Arabic
  font chain accepts exactly the fonts the rest of the text system does.
  The changelog check now also catches section headings Studio can't show.

## 0.10.1 — 2026-11-03

Smart updates work after skipping releases.

### Fixed

- **Smart updates work after skipping releases.** A release only carried a
  binary patch from the release right before it, so if you skipped one,
  updating fell back to the full ~70 MB download. Each release now carries
  patches from the five releases before it: updating from any of them is a
  ~5 MB download.

## 0.10.0 — 2026-11-03

A tidier layout designer, with search.

### Improved

- **A tidier layout designer, with search.** In Studio → Bar, the Left,
  Center and Right zones are now neat columns with their plugins stacked
  in order, and every plugin sits in an aligned grid underneath, grouped
  by category, with a search box that filters as you type. Plugins already
  on the bar show where they are. Click any plugin (or bar item) for a
  small menu to add it to a zone, move it up, down or across, or take it
  off, so dragging is no longer the only way. Thanks for the suggestion
  in #26!

## 0.9.0 — 2026-11-03

Notifications can join the bar. Pointing at a notification always pauses
it.

### New

- **Notifications can join the bar.** Turn on Studio → Notifications →
  **Join the bar** and new notifications drop out of the bar in a drawer of
  its own colour, curving into it, so the two read as one piece. It works
  with a top or bottom bar, notifications on the left, middle or right, and
  follows the bar when it hides. Floating pill bars keep the usual floating
  cards. Off by default.

### Fixed

- **Pointing at a notification always pauses it.** A notification that
  popped up right where the pointer had last left the notifications kept
  counting down while you pointed at it. Now it waits for you.

## 0.8.3 — 2026-11-03

Lighter wallpapers.

### Improved

- **Lighter wallpapers.** A wallpaper smaller than your screen, and the
  depth clock's mask, are now scaled up a row at a time instead of through
  a full-size working copy. On a 4K display, switching to a 2880 × 1620
  wallpaper peaks at 125 MiB instead of 202 MiB, and the start-up peak
  with a 1080p wallpaper and the depth clock drops from 205 to 170 MiB
  (147 to 116 MiB on a 1600 × 1000 display). The scaling is faster too:
  53 ms instead of 96 ms to bring a 1080p picture to 4K. The picture is
  pixel-for-pixel the same, and memory once settled, video memory and
  frame times are unchanged.

## 0.8.2 — 2026-11-03

The sidebar stays open at the screen edge. The session dock stays on its
edge.

### Fixed

- **The sidebar stays open at the screen edge.** With hover to open on,
  resting the pointer on the sidebar's outer edge no longer makes it close
  and reopen over and over. Its scrollbar sits there, and the sidebar took
  the pointer reaching the scrollbar for the pointer leaving.
- **The session dock stays on its edge.** While it springs open, the
  session dock no longer pulls away from the screen edge and leaves a gap;
  it stretches through the bounce instead.

## 0.8.1 — 2026-11-03

A lighter start.

### Improved

- **A lighter start.** Right after it starts, the shell now holds far less
  memory: 15 seconds in, 37–39 MiB instead of 111–123 MiB on a 4K display.
  Its start-up peak is 11 MiB lower, 30–37 MiB lower with a wallpaper,
  because fonts for other scripts load one face each until you see text in
  them, and a wallpaper is put on screen without full-size copies of
  itself. Memory once settled, video memory and frame times are unchanged.

## 0.8.0 — 2026-11-02

Side bars. Mandara speaks Persian, Korean, Urdu and Bengali. Swipe a
notification away. App icons share one shape.

### New

- **Side bars.** A slim bar of icons and pills on the left and right
  edges, holding any plugins you like in three groups; their panels pour
  out sideways. By default they join the top bar into one frame with
  curved corners, or they float apart as glass pills, an island or a slab.
  Pin each one, or let it slide away until your pointer touches its edge,
  and style them to your heart's content: width, item size and style,
  corners, glass, rim light, an accent colour per side and more. Turn them
  on in Studio → Bar → Side bars (or `mandara msg side-bars on`). While
  they're on they take over the widget sidebar's edge; your sidebar comes
  back just as you left it when you turn them off.
- **Mandara speaks Persian, Korean, Urdu and Bengali.** The whole
  interface, Studio and the login screen, with Persian and Urdu laid out
  right to left. Pick yours in Studio → General → Language, or leave it on
  System to follow your desktop.
- **Swipe a notification away.** Drag a notification card sideways and let
  go: it leaves the screen but stays in the notification center. The × still
  dismisses it for good. ([#24](https://github.com/theHamdiz/mandara/issues/24))

### Improved

- **App icons share one shape.** Every app icon in the launcher (all three
  looks), the dock and its Applications drawer now sits on the same
  squircle, so icons drawn as squares, circles or free shapes read as one
  set. Prefer circles, or each icon as its theme draws it? Studio →
  Launcher → App icon shape.
- **Tidier Launcher and Displays pages in Studio.** The launcher looks are
  now three cards of exactly the same size, followed by placement, the
  launcher button, search & results, behaviour and your apps, in that
  order. Displays shows the arrangement with a card per display (so a
  switched-off display is easy to pick again), the selected display's
  settings in neat aligned rows, which displays show each part of the
  shell, and your profiles as equal cards with Apply and Delete.
- **Desktop widgets page, redone.** The preview and your placed widgets
  sit side by side at the top, the selected widget's settings come in
  tidy cards (Style, Place, Look, Shape and frame, Content), and the
  Add a widget gallery is an even grid of tiles that are all the same size.
- **A proper font picker.** Font settings open a floating list next to the
  button instead of stretching the whole row: search right away, move with
  the arrow keys, Page Up / Page Down, Home and End, pick with Enter, and
  close with Esc or a click anywhere else.
- **Studio uses big screens.** On wide windows pages grow wider, card grids
  gain columns, settings sit in two columns, and the plugin store's
  category chips spread across the width; on narrow windows the chips
  become a strip you can scroll or drag.
- **A new logo.** Mandara's logo is now a phoenix rising from a
  Mediterranean wave, in violet, cyan and silver, and the launcher button
  in the bar shows it in colour. Prefer another icon? Pick one in Studio →
  Launcher → Button icon. ([#23](https://github.com/theHamdiz/mandara/issues/23))
- **A tidier widget gallery.** Look-alike widgets now share one tile in
  Studio → Desktop widgets: the clocks are Stacked, Headline, Day block,
  Analog, Digital, Progress, Greeting and Text (plus the depth clock), and
  the monitors are System monitor and Thermals. Pick a look from the
  widget's new **Style** row, with a small preview of each; the widget
  stays where it is and keeps your colours and font. Widgets you already
  placed keep their exact look. ([#23](https://github.com/theHamdiz/mandara/issues/23))
- **Less memory from the start.** Every surface the shell opens (the bar,
  the dock, the invisible strips that reserve the bar's space, popovers,
  the launcher) used to compile its own copy of the drawing shaders. They
  are built once now and shared. Measured right after start: about
  1.4 MiB less of the shell's own memory with the default setup on a 4K
  test session, and 4 MiB less (36.4 → 32.4 MiB) in the demo desktop with
  the dock. Windows that open later skip that work too.

### Fixed

- **Floating panels drag smoothly.** A panel popped out onto the desktop
  now follows your pointer exactly, frame by frame, wherever you drag it.
  Before, it only moved once the pointer had slipped off its grab strip,
  so it stuck and jumped, and letting go over the card often didn't save
  where you put it. You can grab it by its whole top strip or its edges
  (never the panel's own buttons), a plain click never nudges it, and its
  place is saved once, when you let go.
- **Wi-Fi switched off no longer says "Connecting…".** With Wi-Fi off and a
  container or virtual-machine network up, the Network card claimed it was
  connecting. It now reads "Wi-Fi is off".
  ([#24](https://github.com/theHamdiz/mandara/issues/24))
- **Notifications don't get stuck after a click.** Clicking a notification
  usually brings its app forward, and the card thought the pointer was still
  on it, so its countdown froze until you pressed ×. It now carries on as
  soon as the pointer is gone.
  ([#24](https://github.com/theHamdiz/mandara/issues/24))
- **The Screenshot panel gets out of the way at once.** Clicking Region,
  Window, Screen or Record region in the bar's Screenshot panel used to
  fold the panel away slowly, so it lingered on screen and could end up in
  the shot. It now disappears instantly, and the capture waits until it's
  gone.
- **A region selection never gets stuck.** Letting go of the mouse over the
  capture toolbar or past the edge of the screen left the selection stuck,
  and the next click didn't capture. The drag now always ends where you
  let go.
- **Japanese and Chinese stay sans-serif.** Semibold Japanese and Chinese
  text (headings, the selected row) no longer switches to a serif font, and
  Japanese characters use their Japanese forms even when your system
  language is something else.

## 0.7.0 — 2026-11-02

Shortcuts cheatsheet. Task progress. Eye breaks. Presentation mode.

### New

Twelve new plugins. They all ship switched off: turn on the ones you want
in Studio → Plugins, where a new **For developers** shelf collects the
developer tools.

- **Shortcuts cheatsheet.** Every keyboard shortcut, Mandara's and your
  compositor's, in one searchable sheet. Bind
  `mandara msg keybinds toggle` to a key of your choice.
- **Task progress.** Scripts, long builds and AI agents can put a progress
  ring in the bar (`mandara msg progress set build 40%`), with a
  notification when the task is done or fails.
- **Eye breaks.** Gentle 20-20-20 reminders that count only the time you're
  actually at the computer and wait while a game or video is fullscreen.
- **Presentation mode.** One switch for talks and screen sharing: do not
  disturb, keep the screen awake and hide the desktop widgets. Turning it
  off puts everything back the way it was, even if the shell restarted in
  between. It can also switch itself on while you share your screen.
- **Share to phone.** Send clipboard text, a screenshot or a file to your
  phone: scan the QR code and it downloads over your own network, once.
- **Tailscale.** Your tailnet at a glance: peers, direct or relayed
  connections, exit nodes, and connect or disconnect.
- **Uptime monitor.** Watches your sites and services and lets you know
  when one goes down or comes back.
- **Local AI.** See which Ollama models are loaded and how much GPU memory
  they use, and unload them before you start a game.
- **Listening ports.** Which apps listen on which ports and who can reach
  them; open one in the browser or end the app.
- **Git repositories.** Uncommitted changes and unpushed commits across
  your projects, with a terminal one click away.
- **CI status.** GitHub Actions runs of your repositories in the bar, with
  a notification when a run finishes.
- **Crash reports.** Apps that crashed this week, with the report to copy
  and a debugger one click away.

- **Pin a panel, or pop it out.** Point at any open panel and a small tab
  appears with two buttons. **Pin** keeps the panel open while you click
  around and work in other windows. **Pop out** lifts it off the bar into a
  floating card you can drag anywhere and keep beside your work, as many as
  you like. Floating cards come back where you left them after a restart
  (Studio → Bar → Drop-down panels). Also `mandara msg panel pin|float|dock`.
- **Jannah.** A gentle daily reminder of Jannah: a verse or hadith, its
  meaning and one good step for today, in the bar, the sidebar or on the
  desktop. Switched off by default; turn it on in Studio → Plugins.

- **Qur'an** and **Hadith**. Two companion plugins: a Qur'an reader with
  recitation, and a library of the hadith collections. Both are switched off
  by default and download their content only when you turn them on.

- **Mandara speaks Bahasa Indonesia.** The whole interface, Studio and the
  login screen are translated, and dates follow Indonesian conventions.
  Pick it in Studio → General → Language, or let Mandara follow your
  system language.
- **Many more quotes for the Quote widget, all real.** When you haven't
  written your own, the desktop Quote widget now picks from 152 sayings
  instead of six,
  from Ibn Khaldun, al-Mutanabbi and Gibran to Confucius, Seneca, Bashō,
  Tagore, Rumi, Marie Curie, Achebe and Frida Kahlo, plus a few proverbs.
  Every one was checked against its source, so no made-up "famous quotes".
  The card names the work under the author when it fits ("Seneca, On
  Providence"), and each quote is translated into all of Mandara's
  languages, in the author's own words where the original exists.

- **Hide the slider handle.** Prefer a plain fill? Set Themes → Style →
  **Slider handle** to *None* and sliders show just their rounded fill, with
  no handle line. ([#20](https://github.com/theHamdiz/mandara/issues/20))

- **Launcher looks.** Studio → Launcher has a new **Launcher looks** picker
  with three ready-made looks, one click each: **Classic** (the list
  launcher you know, still the default), **Grid** (every app as a large
  icon with category chips; arrows move in all four directions and the
  tiles glide into place as you type) and **Beacon** (a centred glass
  search bar in the style of macOS Spotlight, with Apps, Files, Actions
  and Clipboard buttons beside it and your results grouped under it). You
  can still change any setting afterwards. Scripts can switch too:
  `mandara msg launcher look grid`. The launcher now also frees every icon
  it loaded when it closes.

### Fixed

- **Sliders keep up with your pointer.** Dragging a slider in Studio, such
  as Bar → Height or Notch width, used to trail behind the pointer: every
  tiny move rewrote the whole configuration, and the bar's height made the
  compositor re-tile all your windows, Studio's own included, on every
  step. The handle and its value now follow the pointer on the very next
  frame, the setting is applied at most once a frame, and windows move
  once, when the slider rests. Compositor gaps and borders are rewritten
  once the slider rests too. ([#20](https://github.com/theHamdiz/mandara/issues/20))
- **Bar groups never overlap.** A long window title could run underneath
  the clock in the middle of the bar. Each group now gets the room up to
  its neighbour, a long title ends in an ellipsis there, and on a very
  narrow bar the items nearest the middle make way first. This works in
  every bar style and on every edge. ([#21](https://github.com/theHamdiz/mandara/issues/21))
- **Workspace numbers stay centred.** When an app's icon couldn't be drawn,
  its workspace pill kept an empty space for it and the number sat off to
  one side. A broken icon now falls back to the app's coloured letter, so
  the pill always shows what it made room for. ([#20](https://github.com/theHamdiz/mandara/issues/20))
- **The depth model's download shows its progress.** Studio → Wallpaper
  (and the Wallpaper depth plugin's settings) now shows a live progress bar
  while the depth model downloads, an error with **Retry** if it fails, and
  **Installed** once it's there, with a button to start using it. Before,
  the Download button gave no sign of anything happening.
- **Two monitors, one panel.** Clicking something in the bar opened its
  panel on every monitor's bar at once, and the sidebar slid in on every
  screen. A panel and the sidebar now open only on the monitor you used
  (a shortcut or command opens them on the monitor you're on).
  ([#22](https://github.com/theHamdiz/mandara/issues/22))
- **Desktop widgets per monitor.** Right-click a widget in edit mode and
  pick **Only on this display**, so each screen keeps its own widgets.
  Studio → Desktop widgets → Displays now lists every connected monitor,
  not just the ones in a saved display profile.
  ([#22](https://github.com/theHamdiz/mandara/issues/22))
- **The login screen stays on one monitor.** With two monitors, the
  login screen was stretched across both. It now shows on one, and
  updating Mandara moves an existing login screen over too.
  ([#22](https://github.com/theHamdiz/mandara/issues/22))
- **Filter chips scroll with any mouse.** The clipboard's categories, the
  to-do lists, the note topics and the dock's app categories now scroll
  sideways with a normal mouse wheel, can be grabbed and dragged, and show
  arrows when there are more chips off to the side.

### Improved

- **Sliders have a new look.** Every slider, in Studio and in the shell's
  panels and sidebar, now has a rounded fill, a slim upright handle with a
  small gap on each side, a softer track with a dot at its end, and a
  little spring when you press it. Studio's sliders show their value in a
  bubble above the handle while you drag. ([#20](https://github.com/theHamdiz/mandara/issues/20))
- **A quicker start.** Loading the built-in plugins at startup now takes a
  fraction of the memory work it did (under half a megabyte instead of
  about 16 MB), so the shell is ready a little sooner.
- **A roomier clipboard.** Each entry's buttons appear when you point at
  it, so code, links and text use the whole width of the row. Pinned and
  collected entries keep a small mark. Code previews are only as tall as
  the code, and short snippets read "1 line".

## 0.6.0 — 2026-11-02

Rounded screen corners are on by default.

### Improved

- **Rounded screen corners are on by default.** New setups round all four
  corners of every display, and the edge-frame bar's outer corners round
  with them. If you set Mandara up before this release, turn them on in
  Studio → Sidebars & hover → **Screen corners**; the **Radius** slider is
  next to the switch. ([#19](https://github.com/theHamdiz/mandara/issues/19))

## 0.5.2 — 2026-11-01

The launcher and Alt+Tab open on the right display. Choose the displays
for the launcher and pop-ups.

### Fixed

- **The launcher and Alt+Tab open on the right display.** With more than
  one monitor on Niri, the launcher, the window switcher and the password
  and pairing prompts always opened on the same monitor, whichever one
  Niri listed first, instead of the one you were on. They now follow your
  focus on Niri, as they already did on MangoWM, Hyprland and Umbriel.
  ([#18](https://github.com/theHamdiz/mandara/issues/18))

### New

- **Choose the displays for the launcher and pop-ups.** Displays → Shell
  on each display has a new **Launcher & pop-ups** row for the launcher,
  Alt+Tab, the app installer and the password and pairing prompts. Until you
  set it, it follows **On-screen displays**, so if those show only on your
  main display, the launcher and Alt+Tab now open there too. Choose **All**
  to have them open on whichever display you're on.

## 0.5.1 — 2026-11-01

A missing wallpaper file no longer spins the shell. Big wallpapers switch
with far less memory.

### Fixed

- **A missing wallpaper file no longer spins the shell.** If your
  wallpaper was deleted or moved, Mandara kept trying to load it in a tight
  loop, filling the log and, over time, crashing. It now tries again every
  30 seconds and stays idle in between.

### Improved

- **Big wallpapers switch with far less memory.** Switching to an 8K
  picture used to need about 770 MB for a moment; it now needs about
  300 MB, and a 4K switch needs no extra memory at all. The picture is
  decoded once for everything that uses it (the desktop, the frosted
  menu, the depth effect and the theme colours), and large shrinks no
  longer go through a huge temporary buffer.

## 0.5.0 — 2026-11-01

Umbriel joins MangoWM, Niri and Hyprland; a config doctor that asks your
compositor what's wrong and helps you fix it; desktop widgets as plugins,
with dozens of new widgets and shapes; a depth effect that can use a small
model; a richer clipboard, calendar, bar and wallpaper page; Alt+V for the
clipboard and Print for screenshots.

### New

- **Config doctor: your compositor checks your config.** Mandara asks
  MangoWM, Niri, Hyprland or Umbriel itself whether your config is fine,
  using its own checker on every file your config includes, and explains
  each problem in plain words: where it is, whether it's in your files or
  Mandara's, and what's wrong (an option a compositor update removed or
  renamed, a typo, a broken line, a duplicate keybind, a missing file).
  Studio → Compositor → Config doctor opens the line in your editor,
  comments it out or removes it — always with a backup, checked again and
  undone by itself if it made things worse — and regenerates Mandara's own
  file, leaving out anything your compositor version doesn't support. It
  runs with `mandara setup`, whenever Mandara rewrites its file, and once
  at start-up after your config or compositor changed, with one
  notification for new problems (and *Remind me later*). In a terminal:
  `mandara setup --check` and `mandara setup --fix <id>=comment`.
- **Desktop widgets take any shape.** Every desktop widget can now sit
  on a circle, a squircle, a scalloped cookie, a flower, a pentagon, a
  slanted card, chamfered corners or torn paper, with an outline, a soft
  or hard shadow in any direction, a header line and a frame: a classic
  window, washi tape or a polaroid. Turn and mirror any widget too.
  Studio → Desktop widgets → Shape and frame has them all; widgets you
  already have look exactly as before.
- **Nine new clock faces.** A stacked card clock, the time in a shape
  (that can turn a little every minute), dot-matrix and pixel digits (with
  Eastern Arabic digits drawn dot by dot), a digit in each box with a week
  strip, a slanted HUD clock with the part of the day and the moon, hands
  over giant numerals, an orbit clock, and text lines you write yourself
  from placeholders like `{weekday}` and `{HH}:{mm}`. The analog clock
  gains scalloped and flower dials, dots or numbers, blade hands, a
  seconds dot and the date in a bubble. The greeting clock takes your own
  greetings and a second line.
- **Day, week, month and year progress** as a ring, a wavy ring, a bar or
  a year of dots, with how much time is left.
- **Productivity on the desktop.** A to-do list you tick right on the
  desktop, a sticky note from Notes (pastel, white or your colour, ruled,
  squared or dotted), the focus timer you start and pause with a click, a
  quote card with sayings that change every day (or your own), and your
  notes as tabs along a screen edge. `mandara msg desktop widgets press`
  does what any click on a widget does.
- **Calendars painted on the desktop.** A month with today marked by
  the shape you like, this week on one row, what's coming up with date
  chips, and a big date tile, with your calendar's events.
- **The sky on your desktop.** The sun on its arc from sunrise to sunset
  (the moon walks it at night), tonight's moon and how much of it is lit,
  and a globe lit where the sun is right now with your place and the moon
  over it. Worked out from your location, nothing fetched.
- **More weather layouts:** a friendly sentence about the sky (or your
  own words for each kind of weather), a round disc with a dotted ring,
  and the next hours as a temperature curve.
- **You and your shortcuts on the desktop.** A profile card with your
  picture in any shape, launch tiles for apps, folders and links, quick
  toggles (Wi-Fi, Bluetooth, do not disturb, night light, keep awake, dark
  mode, mute) that change shape when on, volume and brightness sliders you
  click or scroll, and your theme's palette (click a swatch to copy it).
- **A little fun.** A desk cat that breathes, blinks, sleeps at night,
  bobs along to music and purrs when you click it; soap bubbles; a photo
  frame that shows pictures from a folder (a polaroid if you like); any
  picture as a cut-out sticker; and washi tape to stick on things.
- **What plays, painted six ways.** The cover on a turning record, a
  pocket player with an LCD and buttons, the cover cut to a new shape for
  every track, a tall side pill, a halftone (or one-bit) cover, and synced
  lyrics with the current line lit. They show only while a player is
  loaded, and move only while music plays and you can see the desktop.
- **An LED meter visualizer**, and the system monitor as segmented
  meters, tall bars, thermal arcs for temperatures and the fan, or ring
  gauges that are wavy or dotted and start wherever you like. Meters,
  bars and arcs turn amber, then coral, only when a reading needs you: a
  busy processor or a hot GPU when high, the battery when it runs low.
- **Information on the desktop:** a machine card (like a terminal fetch,
  in rows or as tiles), screen time with the last days and your top apps,
  the next prayer in a ring of the day or a list, a search field that
  opens the launcher, and an "at a glance" line with the date, the
  weather and the one thing worth knowing now.
- **Your GitHub year, exchange rates, AI usage and games.** A GitHub
  contribution calendar with your streak, exchange rates for the
  currencies you pick, Claude Code's tokens today and this week (from its
  logs on your computer, with an optional weekly budget) and your Steam
  games as covers you click to play. The GitHub and rates widgets only go
  online once you switch that on in Studio, ask rarely, keep their answer
  for the next start, and never ask while the desktop is covered.
- `mandara msg diagnostics frames` now also reports what the desktop
  widgets' live frames cost (`desktop_live_ms`).
- **Mandara now runs on Umbriel.** Umbriel joins MangoWM, Niri and
  Hyprland as a first-class compositor. The bar shows each screen's
  workspaces, the active workspace's own layout (click it to cycle
  scrolling, dwindle, master and stacking) and your keybind submap.
  `mandara setup` adds one optional include to
  `~/.config/umbriel/config.toml` and writes your binds, window rules,
  border colours, gaps, input and display settings to Mandara's own file;
  Studio's Compositor page gets an Umbriel tab, and old launcher binds or
  a second bar in your Umbriel config are found and retired like on the
  other compositors. Values you set in your own `config.toml` still win.
- **More ways to shape the bar.** Give every bar item a capsule of its
  own (in any bar style) in a soft wash, a card tone or an accent tint,
  with an optional outline and a strength slider. Pick the bar's text
  weight, switch off the hover highlight, and keep extra space between the
  bar and your windows. Studio → Bar has them all.
- **Empty bar space does more.** Besides right-click, a middle click can
  run any hot-corner action (launcher, overview, sidebar, a command…) and
  scrolling can switch workspaces or change the volume.
- **Bar items show what you want.** Workspace pills can show numbers,
  short names or dots, with or without app icons, and hide empty
  workspaces. The active window can show its app, its title or both, up to
  a width you choose. Volume, battery and the media track can show just
  their icons, and the media item can hide while paused.
- **`mandara msg bar hide`, `bar show` and `bar toggle`** put the bar away
  and give its space to your windows until you bring it back (touch the
  edge to peek at it).
- **Your clipboard sorts itself.** Everything you copy is recognised as
  you copy it: plain text, links, Markdown, code (with its language),
  CSS, colours (hex, `rgb()`, `hsl()`, `oklch()` and friends),
  screenshots and other images, or files from your file manager. The
  panel shows each one the way it looks best: a swatch next to a colour,
  tinted code in a monospace font, rendered Markdown, a thumbnail for
  images, a file's icon, name and folder, and a link's site.
- **Filter chips and collections in the clipboard.** Chips above the list
  narrow it to one kind, your pins or a collection, and the search box
  looks through text, kinds, languages, sites and collection names. Make
  collections for anything you want to keep together (a palette, your
  snippets, links for later): the folder button on an entry adds it, a
  right-click on a collection's chip renames it, and collected entries
  survive clears just like pinned ones. Studio → Plugins → Clipboard
  turns the chips off, sets how many lines of code and Markdown a row
  previews and how many collected entries are kept, and every panel action
  has a `mandara msg clipboard …` command too.
- **More desktop widgets.** An analog clock (with an optional sweeping
  seconds hand), the weather with the days ahead, a world clock for the
  cities you care about, a countdown to a date that matters, and system
  gauges: ring meters for CPU, GPU, memory, disk and battery.
- **Every widget can sit on a plate.** Give any widget a frosted glass or
  solid plate behind it, with its own opacity, corners and padding, so it
  reads over any wallpaper. Widgets also gained an alignment setting and
  a strength slider for their shadow or glow.
- **Your numerals, your calendar, your language.** Every widget that shows
  numbers or dates now lets you pick Western or Eastern Arabic digits (or
  follow the language), the Gregorian or Hijri calendar, both, or no date,
  and the language it writes day and month names in. The depth clock's
  date pill follows these too. Widgets you already have look exactly as
  before.
- **Desktop widgets are plugins now.** Clocks, the system monitor,
  decorations, visualizers, the now-playing and calendar cards, weather,
  world clock and countdown each come from their own plugin in Studio →
  Plugins (Desktop widgets). Turn one off and its widgets step aside until
  you turn it back on. Plugin authors can add their own desktop widgets
  too (see PLUGINS.md); the moon phase example now has one.
- **A font for all your widgets.** Typography → Desktop widgets now sets
  the font every widget uses, and any widget can pick its own family from
  the same searchable font list.
- **Your wallpaper greets you in Studio.** Studio → Wallpaper now opens on
  the wallpaper on your desktop, shown large at its own shape with its
  name, size, folder and colours, plus quick buttons to change or open the
  folder, pick one at random and share it with the login screen. Below it
  are all the other wallpapers in your folder: click one (or move with the
  arrow keys and press Enter) to switch, filter them by name, and add any
  of them to a slideshow playlist. Even folders with thousands of
  pictures stay quick.
- **A much richer slideshow.** The new Slideshow tab has a big on / off
  switch, the time of the next change, Previous and Next buttons, one-click
  intervals from 5 minutes to a day (or type your own, like `90m` or
  `2h`), and four orders: shuffle (every wallpaper once before any
  repeats), random, by name and newest first. It can use your wallpaper
  folder, another folder with all its sub-folders, separate folders for
  the light and dark theme, or a playlist you pick. It can change at
  login, only between certain hours, pause during fullscreen apps, on
  battery or while locked, use its own transition, and give each display
  its own wallpaper. Every option is also a `mandara msg wallpaper
  slideshow …` command.
- **A sharper depth clock, if you want it.** The part of your wallpaper
  drawn over the desktop clock now comes from its own built-in plugin,
  *Wallpaper depth*, with two modes in Studio → Wallpaper: *Hand-tuned*
  (what you had, no download) or *Model*, a small depth model (27 MB,
  downloaded once when you pick it) that sees what is near and far in the
  picture. It cuts out antlers, skylines and ridges cleanly, and lets you
  slide the clock deeper into the scene or nearer. It runs once per
  wallpaper at the lowest priority in a separate helper that exits right
  after, so the shell itself uses no extra memory.
- **Place the clock for you.** *Place the clock* (or `mandara msg depth
  place-clock`) moves the desktop clock to where the wallpaper's subject
  rises into it.

### Fixed

- **No more "Key binding conflict" warning on MangoWM.** MangoWM treats
  Play and Pause (and any two names for one key) as the same key, so a
  Mandara shortcut could clash with one you already had. Mandara now
  checks your keys the way MangoWM does, including your keyboard layouts
  and key modes, and leaves yours alone. Niri and Hyprland get the same
  care for keys with two names, like Page Up and Prior.
- **Arabic on desktop widgets stays joined.** Widgets that space out their
  letters (headers, captions, the countdown) no longer pull Arabic words
  apart; spacing now applies only to scripts whose letters stand alone.
- **The volume slider changes what you hear, even with Easy Effects.**
  Easy Effects puts its own output in front of your speakers, and that
  output ignores volume, so the slider in the main menu, the Sound panel,
  your volume keys and the on-screen display moved nothing. They now follow
  the device your sound really plays on.
- **The main menu's side rail sits exactly in the middle**, with the same
  space above it as below.
- **A calm login screen preview in Studio.** The preview no longer drifts
  or judders: it shows your wallpaper standing still and only moves when
  you try something out or change a setting.

### Improved

- **Alt+V opens the clipboard, and Print takes screenshots.** Alt+V joins
  Super+Shift+V for the clipboard; Print captures the screen, Alt+Print the
  focused window and Ctrl+Print opens the snipping tool. Keys you already
  use for something else stay yours. Change any of them in Studio →
  Keyboard shortcuts (the Clipboard and Screenshot chips add new ones).

- **New artwork for the new plugins.** The depth effect and every desktop
  widget plugin have their own logo and a painted store cover in the
  Corniche, Twilight and Obsidian palettes.

- **The date stays readable over a depth wallpaper.** The clock's digits can
  still tuck behind the wallpaper's subject, but the date line now comes to
  the front as soon as anything covers it, and *Place the clock* aims for a
  lighter overlap so no digit disappears.

- **Sidebars fit the bar like puzzle pieces.** A flush sidebar now uses
  the bar's own material and meets it with the same curved joins in every
  style: it merges into the notch, hangs from the edge frame, carries the
  hairline's accent line down its edge and continues a side bar's strip,
  with clean curves into the screen edges.
- **The main menu's glass always shows your wallpaper.** Until its frosted
  copy is ready (or when there is no wallpaper to frost) the menu stays
  solid instead of letting desktop widgets show through.
- **A calendar worth opening.** The clock's drop-down is redesigned: the
  time sits on a glass hero beside a page-a-day tile, and the month below
  slides from page to page with the arrows, **Today**, the scroll wheel or
  the keyboard (arrows, Page Up / Down, Home). Click any day to see its
  events; today lists what's coming up and marks the one happening now.
  Weekends and the neighbouring months' days are set apart, each calendar
  keeps its own dot colour, and the panel no longer cuts off its agenda.
  New in Studio → Date, time & location: Hijri dates, Eastern Arabic
  numerals and your weekend days (all off or automatic, so your calendar
  looks as before until you turn them on). Scripts get `calendar goto` and
  `calendar day`.

- **Arranging widgets is smooth now.** Dragging a widget in Studio's
  preview or on the desktop follows your pointer at your display's full
  frame rate: the widget slides as it is and is painted once where you
  drop it, sliders apply at most once per frame, and a widget behind the
  wallpaper's subject no longer makes the subject redraw on every move.
  Studio also stopped quietly reloading the wallpaper preview over and
  over when its path started with `~`, and the preview now uses the same
  fonts as your desktop.

- **A tidier Wallpaper page.** Its settings are now in tabs: Wallpaper,
  Slideshow, Fit & effects (fill, transitions, light and dark wallpapers,
  video and depth), and Generator and Online when those plugins are on.
  The wallpaper generator no longer sits at the top of the page.
  `mandara studio wallpaper --tab slideshow` opens a tab directly.
- **The slideshow costs nothing while it's off.** It used to check a timer
  every 30 seconds even when switched off; now it only wakes when a change
  is due.

- **"My masks only" is gone.** Your own masks still win over anything
  Mandara finds; if you had the subject mask switched off, the depth
  effect stays off.
- **Fresh screenshots everywhere.** The README has a new Desktop widgets
  section, and the guides show today's Studio pages, the new plugin
  covers, the main menu, the clipboard with its kinds and collections, the
  notch bar with a sidebar fitted to it and the depth clock.
- **A shorter README and a real documentation folder.** The front page on
  GitHub is now a quick tour with a few screenshots and the install
  command. Everything else moved, word for word, into the `docs` folder:
  one page per topic (install, usage, your desktop, dock and launcher,
  wallpapers, plugins, Studio and more), with an index to start from.
- **Back-to-back releases no longer trip over each other.** A release that
  waited behind another one used to fail when it tried to save its version
  bump. It now starts from the latest code, so both go through.

### Under the hood

- **Plugin art takes less space.** Built-in plugin icons are now embedded as
  lossless WebP: the same pixels, about a fifth fewer bytes, so 58 plugins
  with their new artwork still fit the old size budget.

- **Fresher, leaner building blocks.** Mandara's libraries are updated to
  their latest versions (including the engine that runs plugins), and
  parts of them it never used are switched off, so the shell links fewer
  duplicate libraries.

## 0.4.0 — 2026-11-01

A new main menu, a Notch bar that hangs from the top edge, your wallpaper
on the login and lock screens (which now share one design), a far more
customisable login screen with ready-made looks, plus fixes for night
light, media keys, album art, the process list and logging out.

### New

- **A new main menu.** Right-clicking empty bar space opens a control
  centre: your profile, what's playing, the time and weather, quick
  toggles and a volume slider on its home page, then pages for apps and
  tools, themes and your session (Lock, Log out, Sleep, Restart, Shut
  down). A rail down its side jumps to the sound, network, Bluetooth,
  system monitor, weather, calendar and notification panels, and to
  Studio. It's frosted glass over your wallpaper with solid cards on top;
  Studio → Bar → Main menu sets how see-through it is, or makes it solid.
- **Choose what right-clicking the bar opens.** Studio → Bar → "Right-click
  on empty bar space" picks the bar's main menu or the desktop's menu.
- **A Notch bar.** A new bar style that hangs from the top edge, narrower
  than the screen, with curved shoulders where it meets the edge and
  rounded corners below; panels pour out of it. Pick "Notch" in Studio →
  Bar → Presets for the full look, or set the style yourself and tune its
  width (Studio → Bar → Notch width).
- **Group capsules.** Each group of bar items can sit on a soft capsule of
  its own (Studio → Bar → Group capsules), on the edge frame, the hairline
  and the notch.
- **Design the login screen your way.** Mandara Login can now put the
  sign-in on a card (size, padding, corners, fill, border, a back button and
  the session picker inside it), show your picture without a frame, put the
  sign-in button beside the field, give the focused field an accent border,
  hide what you type as varied shapes instead of dots, use a full-width
  session field and outlined power buttons, show a logo, and offer a colour
  scheme switcher people can use right on the login screen.
- **Ready-made login looks.** Studio → Login screen → Looks applies a whole
  design in one click: Mandara's own, or "Midnight card", a quiet clock over
  one outlined card in midnight navy and citrine. Change anything after.
- **Pick fonts from a list.** Every font setting is now a searchable list of
  the fonts on your system, each shown in its own face. You can also type a
  name you haven't installed yet. Typography has new per-surface fonts too:
  the bar, panels and plugins, desktop widgets, the lock screen and its
  clock, and Studio itself, each following the interface font until you
  pick one. The login screen has its own text font as well.
- **A new theme, Night Citrine.** Deep midnight navy with pale citrine, soft
  lavender and mint, for the shell and the login screen.
- **Your wallpaper on the login screen.** Mandara Login now shows the
  wallpaper of whoever is picked, and switches as you pick someone else.
  Your session shares a copy for it (Studio → Wallpaper → "Show on the
  login screen", on by default; Studio → Login screen → "Each person's own
  wallpaper" turns it off for everyone). People without one see the usual
  backdrop. Apply your login screen settings once in Studio after
  updating, so the shared folder is created.
- **A settings button on the weather card.** The weather card in the bar
  panel and the sidebar has a button in its corner that opens Studio on
  every weather setting.

### Improved

- **A calmer Login screen page in Studio.** The preview sits beside what
  you do with it (apply, full screen, and "Try it" buttons that play the
  entrance, typing, a wrong password or a sign-in), so the settings get
  most of the page. One slim row of tabs follows the way you work: looks,
  layout, background, clock, sign-in, session, theme, motion, and the login
  manager last. Settings that depend on another one appear only when it's
  on (the card's size and colours once the card is on, the video options
  only for a video backdrop), and the logo and the colour scheme switcher
  have their own on/off switch. The preview also shows your real
  wallpaper, the same one the login screen gets.
- **The sound spectrum moves to the app that's playing.** In the sound
  panel the live bars now sit under the app actually playing, such as
  Spotify, instead of under the output, which with EasyEffects showed them
  under EasyEffects. With nothing playing they stay under the output.
- **The weather panel fits what it shows,** without the empty space at its
  bottom.

- **The login and lock screens look like one screen.** Both now have the
  date over a bold clock, your picture and name a little below the middle,
  and a wider password field, in the same proportions on every screen size.
  The lock screen also blurs and darkens your wallpaper much less, so you
  can actually see it. If you changed those settings yourself, they stay.

### Fixed

- **Night light works on Intel laptops.** Some graphics chips, Intel ones
  among them, use colour tables larger than Mandara expected, and Mandara
  sent a shortened table the compositor refused, so the screen never
  warmed. It now sends the full table.
- **Media keys work.** Play/pause, next and previous (often F4–F6 on
  laptops) and the microphone mute key now control your music, and the
  laptop brightness keys work on installs from before they were added.
  Keys your own compositor config binds are left alone.
- **Album art shows up.** Covers from players such as Spotify were saved
  without a file extension, so they never loaded. They're now saved and
  read properly, and images are recognised by their contents everywhere.
- **"All processes" opens the process list.** The link in the system
  monitor did nothing, because the process list is switched off on new
  installs. It now switches it on and opens it.

- **Log out works on MangoWM.** The power menu's Log out button (the dock
  that slides in from the right when you press the power button) did
  nothing on MangoWM: Mandara asked MangoWM to quit but hung up before
  MangoWM answered, and MangoWM drops a request whose sender has gone. It
  now waits for the answer, so Log out ends your session. If MangoWM can't
  be reached, it asks logind to end the session instead.
- **The power menu tells you when something fails.** Lock, Log out, Sleep,
  Restart and Shut down used to fail silently, for example when the system
  refused or a service wasn't running. Now a notification says what went
  wrong. Lock also uses Mandara's own lock screen directly when logind
  can't be reached, and Lock and Log out now always target your own
  session.

- **Night light says why when it can't warm your screen.** Turning night
  light on used to show "Warm" even when nothing changed, for example when
  another night-light app such as wlsunset or gammastep already controls
  the screen colours, or when the compositor or display driver refuses the
  change. Mandara now shows a notification that names the app when it finds
  one, and `mandara msg nightlight status` lists it too. If night light ever
  loses its connection to the compositor, turning it off and on again
  reconnects it.

### Under the hood

- **Warnings are errors.** Every compiler and linter warning now fails the
  build, across the whole project, and the ones already there are fixed.
- **Version numbers follow what changed.** A new feature anywhere in the
  shell now makes a minor release (like 0.4.0), not only one in its startup
  code. Signed updates came out as 0.3.4 because of this; the next release
  with a new feature gets the minor number.

## 0.3.4 — 2026-10-31

Signed releases: Mandara now checks that an update really comes from its
maker before installing it.

### Improved

- **Signed updates.** Every release is now signed with Mandara's own release
  key, and Studio's Update now, `mandara update` and `mandara install` check
  that signature before installing anything. If someone replaced the files
  of a release on GitHub without the key, Mandara refuses the update and
  tells you why, instead of installing it. To update, open Mandara Studio
  (click the grid button at the start of the bar, or press Super+Space and
  search for "Studio"), go to About and press Update now.

## 0.3.3 — 2026-10-31

The last open finding from the security review, and icons that say what
they do.

### Fixed

- **Your own copy of Mandara never runs as root anymore.** Studio's
  administrator actions (switching the login screen, applying its look,
  unlocking keyrings at login) used to run the `mandara` in your home folder
  as root, which your account, or malware in it, could replace before you
  approved the prompt. They now only run a copy that root owns and nobody
  else can change: a package's `mandara`, or Mandara's new admin helper.
  `mandara install` sets the helper up for you; on an existing install,
  Studio sets it up the first time it needs it, with one extra approval.

### Improved

- **Icons that say what they do.** The wallpaper generator now uses a
  brush, "Surprise me" a die, and What's new a release-notes page, instead
  of generic sparkles. Star counts for plugins and cursor themes are
  written out ("1.2k stars") instead of a star symbol.

## 0.3.2 — 2026-10-31

A security release. Thank you to the person who reviewed Mandara and
reported what they found on GitHub.

### Fixed

- **Plugins stay in their sandbox.** A plugin with the `commands`
  permission could ask Mandara to run any command, including ones that
  start programs or add themselves to your startup apps. Now plugins may
  only use the interface: open panels, control media and volume, post
  notifications, add notes and to-dos. Everything else is refused, and
  Studio describes the permission honestly.
- **A window's title can't change your compositor config.** Picking a
  running window in Studio's window rules copied its title into your
  MangoWM or Hyprland drop-in as-is, so an app could choose a title that
  added its own line. Titles are now cleaned before they're written, for
  every compositor.
- **Plugins can't freeze the shell or eat its memory.** Each plugin gets at
  most 64 MiB, a plugin can no longer sleep past its time limit, and the
  size of what it draws is capped. A plugin that crosses a limit is simply
  switched off.

### Improved

- **Marketplace plugins stay with their publisher.** If a plugin's
  repository is renamed or handed to someone else, Mandara stops updating
  it instead of quietly following, and the first install is now checked
  against the release's checksums too, not just updates.

## 0.3.1 — 2026-10-30

Multi-monitor setups get the right sizes everywhere, the clock keeps up
with time changes, and a handful of fixes from your reports on GitHub.

### Fixed

- **The bar and dock fit each monitor again.** With two monitors, starting
  Mandara right after a compositor reload could give each monitor's bar
  and dock the other one's size, leaving the laptop without a bar and a
  small bar floating in the middle of the big screen. Mandara now matches
  every surface to its monitor by name, so the order the monitors are
  listed in no longer matters.
- **Full-screen overlays cover the screen you're on.** The session menu,
  wallpaper picker, window switcher and password dialogs opened on a
  bigger second monitor used to be laptop-sized and centred. They now open
  on the monitor you're using, at its size.
- **The clock follows time changes right away.** Changing the time zone,
  switching on automatic time, or the clock being corrected from the
  internet now updates the bar, the desktop clock and the lock screen at
  once, instead of after you change the clock format or wait for the next
  minute.
- **Even buttons in Themes → Looks.** "Restore my look" was taller than
  the buttons next to it. They're all the same size now.
- **The new-note button works again.** Pressing + in the Notes panel or
  card created a note and threw it away in the same moment, because
  Mandara tidies up empty notes you leave behind and the brand-new note
  was still empty. Now the note you just opened stays put until you've
  typed something, and an empty one is only cleaned up once you leave it.

### Improved

- **Pomodoro settings are one click away.** The Pomodoro panel and card
  have a settings button that opens their Studio page, where you choose
  how long focus sessions, short breaks and long breaks last, and how many
  sessions come before a long break.
- **Your wallpaper folder follows your language.** New installs keep
  wallpapers in the Wallpapers folder inside your own Pictures folder, for
  example ~/Imagens/Wallpapers on a Portuguese system, instead of always
  ~/Pictures/Wallpapers. If you already have wallpapers in
  ~/Pictures/Wallpapers, Mandara keeps using it.
- **New lengths show right away.** Change the focus or break length while
  the timer hasn't started and it updates on the spot. A session that's
  running or paused keeps its time.

## 0.3.0 — 2026-10-30

A calmer, tidier Studio, and your clock and your location finally agree
with each other.

### New

- **Time zone and internet time in Studio.** Studio → Date, time &
  location now shows your system clock: its time zone, with a search to
  change it, and a switch to set the time automatically from internet time
  servers. Mandara asks for your password before changing either.
- **A heads-up when your clock is in the wrong time zone.** If your
  clock's time zone doesn't match the place you've set, Studio tells you,
  for example "Alexandria is in Africa/Cairo, but your clock uses
  Asia/Riyadh", and fixes it in one click. A wrong time zone puts the bar,
  the lock screen and prayer times off by an hour, and it often only shows
  when daylight saving time starts or ends. Scripts can use `mandara msg
  time` too.

### Improved

- **Studio is much easier to find your way around.** Every page is now a
  short list of collapsible sections, so instead of one long scroll you
  see what a page holds at a glance. A closed section shows a preview of
  its settings and how many you've changed, and its Reset works without
  opening it. The first section opens for you, Studio remembers the ones
  you open, and pages with several sections have Expand all and Collapse
  all next to the title. Search still opens everything.
- **Related settings live together.** The bar's layout, spacing and screen
  frame are now separate sections, and so are its drop-down panels and how
  they animate. Pop-ups are split into where they appear and what they
  show, the launcher's results have their own section, and the Themes,
  Wallpaper and Launcher sections are ordered from everyday to occasional.
- **Long extras tuck away.** Designed themes, MangoWM's tag & layout
  studio, which displays show each part of the shell, and the sound
  previews start folded, so the settings you use most come first.
- **One location really is one location.** Weather and prayer times now
  follow the location in Studio → Date, time & location by default, so
  typing your coordinates there is enough. A plugin only uses a place of
  its own if you give it one, and "Use one location everywhere" still
  overrides even that.
- **Clearer "Locate me" errors.** When your system's location service
  (GeoClue) can't find you, which happens a lot because many Linux systems
  ship it without a lookup service, Mandara now says so and suggests IP
  lookup or typing your city.

## 0.2.0 — 2026-10-30

A lock screen that accepts your password, brightness controls for laptops,
and release notes you can read right inside Mandara.

### New

- **Brightness slider.** The sidebar's quick settings now have a
  brightness slider, right under the toggles. It shows up on laptops, and
  on desktops whose monitors support DDC/CI.
- **Brightness keys just work.** The laptop brightness keys now change the
  screen brightness out of the box, with the on-screen display. If your
  compositor config already binds them, Mandara leaves yours alone.
- **What's new in Studio.** Studio → About has a new What's new card with
  every release's notes. The version you're running starts open, and you
  can open any other release to read what it brought.
- **See what's coming before you update.** When a new version is out, the
  update card in Studio and `mandara update` list what's in it before you
  install it, and `mandara update apply` shows what's new once it's done.
- **`mandara changelog` in your terminal.** It shows this version's notes,
  or `mandara changelog 0.1.1` for one release, `--since 0.1.0` for
  everything an update brought, and `--all` for the whole history.
  `--markdown` and `--json` are there for scripts.

### Fixed

- The lock screen could say your password was wrong when it wasn't. This
  happened when Mandara's own PAM file was installed, for example by the
  Arch packages: it only described how to check passwords, so the extra
  account check fell back to a rule that refuses everyone. The lock screen
  now only checks your password, like other screen lockers do, and the PAM
  file is complete too. You don't need to change anything; updating fixes
  it. Thanks for reporting it on GitHub!

### Under the hood

- Each GitHub release now uses its changelog entry as its release notes,
  and the release pipeline dates the entry when it ships.
- The demo sandbox used for screenshots and tests can no longer reach real
  monitors over DDC/CI.

## 0.1.2 — 2026-10-30

A small release that makes notifications and the notification center get
along.

### Fixed

- Opening the notification center now clears the pop-up cards off the
  screen. The cards that were showing move into the list, and anything
  that arrives while the center is open lands straight in it, already
  marked as read, instead of popping up on top of it. Close the center
  and new notifications pop up as usual again. This works the same for
  the notification panel and the sidebar's Notifications tab. Thanks for
  the report on GitHub!

## 0.1.1 — 2026-10-30

The first round of fixes from your feedback on 0.1.0. Thank you to
everyone who tried it, reported bugs and opened issues.

### Improved

- **Calmer out of the box.** Fewer plugins start switched on (21 of 43),
  so a fresh install feels lighter. Wallhaven browsing and cursor themes
  are now optional plugins. They're off by default, and off really means
  off: no network calls and no cursor changes. If you're upgrading, you
  keep exactly the plugins you had.
- **Theming your other apps is now your choice.** GTK, Qt/Kvantum,
  terminals, editors and compositor borders all start switched off.
  Mandara remembers what it changes, and switching an app off puts its
  original files back. Coming from 0.1.0? Your existing files stay as
  they are. To hand an app back to Mandara, or to clean it up, switch it
  on (or on and off again) in Studio → Themes → Other apps.
- **Tidier Studio.** Scroll bars are slim and hide when you're not using
  them. Looks and Designed themes show as compact swatch lists, with big
  previews one click away, and Other apps is a neat grid of tiles.
- **Liquid MangoWM tags.** Every active tag gets its own pill, and
  neighbouring active tags melt into each other with a smooth liquid
  bridge. Before, viewing tags 1 and 3 together only highlighted tag 1.

### Fixed

- Volume sliders follow your pointer again, even on slower machines.
  They draw where your pointer is while you drag, keep dragging when the
  pointer slips off the thin track, and only send the newest value to the
  audio server, so nothing lags behind. Every slider in the shell gets
  this.
- Rows in Studio light up as soon as your pointer moves onto them, not
  only after you scroll. This was a small GPUI quirk, fixed for every
  hover effect in Studio and the shell's panels.
- The wallpaper picker no longer leaks memory. It used to grow by about
  40 MB every time you opened it. It also can't get stuck invisible while
  holding on to your keyboard, it opens at the right size on every
  display, and an unreadable image now shows a cross instead of loading
  forever.
- The desktop's right-click menu opens at your pointer on displays you
  plug in after Mandara starts, and it can no longer crash the shell by
  asking for a zero-size window.

### Under the hood

- Installing from the Arch recipes in `packaging/aur` works now. Every
  release fills in their real version and checksums.
- The release pipeline's version bump got two fixes, so releases build
  cleanly from start to finish.

## 0.1.0 — 2026-10-29

The first public release of Mandara Shell: a design-first Wayland desktop
shell for MangoWM, Niri and Hyprland, written entirely in Rust on GPUI.

### New

- **One fast native binary.** The bar, dynamic island, dock, launcher,
  sidebar, notification center, wallpaper engine, lock screen, login
  manager and settings studio all run in a single process, rendered on
  the GPU with real spring physics. The whole shell stays under 100 MiB
  of RAM, with about 0.1% CPU when idle.
- **First-class MangoWM, Niri and Hyprland.** Tags or workspaces, live
  window rules, keybinds and layouts. Mandara never overwrites your
  config: it writes its own drop-in file and adds a single include line.
- **Mandara Studio.** Every setting, applied the moment you change it:
  colours, bar styles, spring physics, panels, the compositor, audio,
  displays, login screen and plugins.
- **Colour that follows your wallpaper.** Material 3 palettes extracted
  from your wallpaper, smooth OKLCH colour transitions, and Alexandrian
  signature themes (Mandara Corniche, Montaza Twilight, Mandara Obsidian)
  next to community favourites.
- **Wallpapers with depth.** A desktop clock that tucks behind the
  subject of your photo, AV1 video wallpapers, and a built-in wallpaper
  generator with twelve styles, up to 8K and seamless video loops.
- **Plugins.** 43 built-in plugins, plus sandboxed WebAssembly plugins
  from a community marketplace. Community plugins are checked before they
  install, and ones that fail the check are flagged.
- **Updates by binary patch.** `mandara update` downloads a few
  megabytes instead of the whole release, with the full download as a
  fallback.
- **One-command install.** `mandara install` sets up the binary, the
  packages it needs, your compositor and the login screen, and
  `--dry-run` shows you everything first.
- **Ready for scripts and agents.** Almost everything the UI does is a
  documented `mandara msg` command with JSON replies.
- **Ten languages**, including right-to-left Arabic.

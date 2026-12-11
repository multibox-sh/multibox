# Terminal integration

It's extremely common to be working in multiple sandboxes at once.
Because sandboxes are terminal based, it's easy to get lost and spend a lot of time finding the right sandbox.
Sometimes you even get confused and enter a prompt into the wrong place.

For this reason, a core feature of MultiBox is terminal management.

The current implementation is specific to [kitty](https://sw.kovidgoyal.net/kitty/),
since it offers rich scripting, but extension to other terminals in the future is possible.

## Using terminal integration

(See setup instructions below)

A global keybinding (`control-shift-k` by default) pops up a terminal
window where you can select any active sandbox, whether it has an existing window
or not.

![Popup to select a sandbox](images/select-popup.png)

You can also hit `n` and create a new one:

![Popup to create a sandbox](images/create-popup.png)

Either way, the result is a terminal window with two panes ("windows" in Kitty
terminology) - one for the agent,
and one for a shell, where the user can test things out or run `tuicr` to review
work in progress.

![Terminal window with agent and shell](images/terminal-window.png)

The agent keeps running until the sandbox is stopped (`openshell sandbox stop`) or deleted
(`openshell sandbox delete`). Just close the window to leave it active in the background.

Useful Kitty keybindings:

- `control+shift+[` / `control+shift+]` - move between panes
- `control+shift+l` - toggle layouts to allow seeing all the panes or focusing on one

## Setting up Kitty for remote control

In your `~/.config/kitty/kitty.conf`

```
allow_remote_control socket-only
listen_on unix:/tmp/mykitty # MacOS
# listen_on unix:@mykitty # Linux
```

## Setting up a Global macOS keybinding

Install [skhd](https://github.com/asmvik/skhd), and in your ~/.skhdrc

```
ctrl + shift - k : /opt/homebrew/bin/kitten @ --to "unix:$(echo /tmp/mykitty-*)" launch --type=os-panel --os-panel layer=top --os-panel edge=center-sized --os-panel lines=20 --os-panel columns=80  --os-panel focus-policy=on-demand --color background=#0000aa --color foreground=#ffffff mbox select --kitty
```

This assumes that kitty was installed via homebrew. If `mbox` isn't in the PATH kitty uses, give the full path to `mbox`.

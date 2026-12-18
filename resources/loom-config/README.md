# Loom starting configuration

A general-purpose starting point for Loom, split into `cfg/*.kdl` files like the
maintainer's own setup. It deliberately leaves out personal choices: specific
applications, hardware outputs, HDR helper output, shell integration and
autostart of optional daemons.

Copy the tree and edit it:

```sh
cp -r resources/loom-config ~/.config/loom-niri
# then read every "cambia" comment and adjust
```

`config.kdl` includes every file. Everything here is optional: delete the
includes you do not want.

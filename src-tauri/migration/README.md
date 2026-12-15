The macOS config overlay ships resources that the v1.9.27 process opens after
the updater swaps the bundle and before the user restarts. Both helper paths
use the same binary signed by the release script.

The installer snapshot is byte-for-byte identical to the v1.9.27 release.
Hunt reads the v2 installer in development and in the bundle. Give future
installer revisions a new resource path when their bytes change.

TODO: Remove the compatibility overlay, its symlink, and the v1.9.27 installer
snapshot after the next release.

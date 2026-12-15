The macOS config overlay ships resources that the v1.9.27 process opens after
the updater swaps the bundle and before the user restarts. Both helper paths
use the same binary signed by the release script.

TODO: Remove the compatibility overlay and its symlink after the next release.

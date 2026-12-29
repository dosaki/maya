// pnpm (11.1 at least) leaves the folder out of a GitHub dependency's
// locked tarball, so an install from an empty store unpacks the whole
// repository in place of `path:<folder>` (mdterm's root, not @mdterm/swap).
// Put the folder back from the package's own key before the lockfile is
// written.
module.exports = {
  hooks: {
    afterAllResolved(lockfile) {
      for (const [key, pkg] of Object.entries(lockfile.packages ?? {})) {
        const folder = /#path:([^()]+)/.exec(key)?.[1];
        if (folder && pkg.resolution?.tarball && !pkg.resolution.path) {
          pkg.resolution.path = folder;
        }
      }
      return lockfile;
    },
  },
};

/* See README.md. Selects libarchive's Nettle 3 call signatures. */
#ifndef TOSS_NETTLE_VERSION_H
#define TOSS_NETTLE_VERSION_H

#define NETTLE_VERSION_MAJOR 3
#define NETTLE_VERSION_MINOR 0

static inline int nettle_version_major(void) { return NETTLE_VERSION_MAJOR; }
static inline int nettle_version_minor(void) { return NETTLE_VERSION_MINOR; }

#endif

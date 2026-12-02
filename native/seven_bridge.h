#pragma once
#include <stddef.h>
#include <stdint.h>
#include <wchar.h>

struct UzInput {
  void *context;
  uint64_t length;
  int (*read)(void *, void *, uint32_t, uint32_t *);
  int (*seek)(void *, int64_t, uint32_t, uint64_t *);
  void (*close)(void *);
};

struct UzVolume {
  void *context;
  int (*open)(void *, const wchar_t *, UzInput *);
};

struct UzOutput {
  void *context;
  int (*begin)(void *, uint32_t);
  int (*write)(void *, const void *, uint32_t);
  int (*end)(void *, uint32_t);
};

struct UzMeta {
  uint64_t size;
  int64_t modified;
  uint32_t flags;
  uint32_t length;
};

// Flags: directory, blocked, encrypted, known size, known timestamp (bits 0–4).
// Status: 0 success, 1 invalid format, 2 password, 3 archive error, 4 I/O or limit.

struct UzCreateItem {
  const wchar_t *path;
  uint64_t size;
  uint64_t mtime;
  uint32_t directory;
};

struct UzCreateCallbacks {
  void *context;
  int (*open)(void *, uint32_t, UzInput *);
  int (*progress)(void *, uint64_t);
  int (*write)(void *, const void *, uint32_t);
  int (*seek)(void *, int64_t, uint32_t, uint64_t *);
  int (*resize)(void *, uint64_t);
};

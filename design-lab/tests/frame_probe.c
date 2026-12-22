// Private Wayland test display only. Compare adjacent samples of a
// two-line effect without saving or sending any image data.
#define _GNU_SOURCE
#include "clip.h"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
static struct wl_output *out;
static struct wl_shm *shm;
static struct zwlr_screencopy_manager_v1 *mgr;
static struct wl_buffer *buf;
static int x, y, w, h;
static unsigned char *p, *prev;
static size_t n;
static int count, changes, top, bottom;
static double begin, end, latest, worst;
static int slow, partial;
// Store intervals only, no image data. Enough for 20s at 800 Hz.
static double gaps[16000];
static int compare_gap(const void *a, const void *b) {
  double x = *(const double *)a, y = *(const double *)b;
  return (x > y) - (x < y);
}
static void global(void *d, struct wl_registry *r, uint32_t key,
                   const char *name, uint32_t ver) {
  if (!strcmp(name, "wl_shm"))
    shm = wl_registry_bind(r, key, &wl_shm_interface, 1);
  if (!strcmp(name, "wl_output") && !out)
    out = wl_registry_bind(r, key, &wl_output_interface, 1);
  if (!strcmp(name, "zwlr_screencopy_manager_v1"))
    mgr = wl_registry_bind(r, key, &zwlr_screencopy_manager_v1_interface, 1);
}
static void remove_global(void *d, struct wl_registry *r, uint32_t key) {}
static struct wl_registry_listener registry = {global, remove_global};
typedef struct zwlr_screencopy_frame_v1 Frame;
static void buffer(void *d, Frame *f, uint32_t fmt, uint32_t width,
                   uint32_t height, uint32_t stride) {
  if (width != (uint32_t)w || height != (uint32_t)h || !stride ||
      stride > 65536 || (buf && (size_t)height * stride != n))
    exit(3);
  if (!buf) {
    n = (size_t)height * stride;
    int fd = memfd_create("pixels", MFD_CLOEXEC);
    if (fd < 0 || ftruncate(fd, n) != 0)
      exit(3);
    p = mmap(NULL, n, PROT_READ, MAP_SHARED, fd, 0);
    prev = calloc(n, 1);
    if (p == MAP_FAILED || !prev)
      exit(3);
    struct wl_shm_pool *pool = wl_shm_create_pool(shm, fd, n);
    buf = wl_shm_pool_create_buffer(pool, 0, width, height, stride, fmt);
    wl_shm_pool_destroy(pool);
    close(fd);
  }
  zwlr_screencopy_frame_v1_copy(f, buf);
}
static void flags(void *d, Frame *f, uint32_t t) {}
static void failed(void *d, Frame *f) { exit(3); }
static void again(void);
static void ready(void *d, Frame *f, uint32_t hi, uint32_t lo, uint32_t ns) {
  zwlr_screencopy_frame_v1_destroy(f);
  double t = ((uint64_t)hi << 32 | lo) + ns / 1.e9;
  if (!count)
    begin = latest = t;
  end = t;
  int a = !!memcmp(p, prev, n / 2),
      b = !!memcmp(p + n / 2, prev + n / 2, n / 2);
  if (count++) {
    top += a;
    bottom += b;
    changes += a || b;
    if (a != b)
      partial++;
    if (a || b) {
      double delta = t - latest;
      if ((size_t)changes <= sizeof(gaps) / sizeof(*gaps))
        gaps[changes - 1] = 1000 * delta;
      if (delta > 0.012)
        slow++;
      if (delta > worst)
        worst = delta;
      latest = t;
    }
  }
  memcpy(prev, p, n);
  if (end - begin < 20)
    again();
}
static struct zwlr_screencopy_frame_v1_listener listener = {buffer, flags,
                                                            ready, failed};
static void again(void) {
  Frame *f =
      zwlr_screencopy_manager_v1_capture_output_region(mgr, 0, out, x, y, w, h);
  zwlr_screencopy_frame_v1_add_listener(f, &listener, NULL);
}
int main(int argc, char **argv) {
  const char *ad = getenv("AGENT_DISPLAY");
  if (!ad || strncmp(ad, "ad", 2) || !ad[2] ||
      strspn(ad + 2, "0123456789") != strlen(ad + 2) || argc != 5) {
    fprintf(stderr, "Use agent-display run on your private test display with x "
                    "y width height\n");
    return 2;
  }
  x = atoi(argv[1]);
  y = atoi(argv[2]);
  w = atoi(argv[3]);
  h = atoi(argv[4]);
  if (x < 0 || y < 0 || w < 1 || h < 2 || w > 4096 || h > 4096 || h % 2)
    return 2;
  struct wl_display *disp = wl_display_connect(NULL);
  if (!disp)
    return 3;
  struct wl_registry *r = wl_display_get_registry(disp);
  wl_registry_add_listener(r, &registry, NULL);
  wl_display_roundtrip(disp);
  if (!out || !mgr || !shm)
    return 3;
  again();
  while (end - begin < 20)
    if (wl_display_dispatch(disp) < 0)
      return 3;
  double seconds = end - begin;
  if (end - latest > worst)
    worst = end - latest;
  printf("%d samples in %.3fs, %.2f Hz, %.2f fps (top %.2f, bottom %.2f), %d "
         "split updates\n",
         count, seconds, (count - 1) / seconds, changes / seconds,
         top / seconds, bottom / seconds, partial);
  printf("%d intervals >12 ms, longest gap %.2f ms\n", slow, 1000 * worst);
  if (changes && (size_t)changes <= sizeof(gaps) / sizeof(*gaps)) {
    qsort(gaps, changes, sizeof(*gaps), compare_gap);
    printf("Visible update gaps in ms, p50 %.2f, p95 %.2f, p99 %.2f\n",
           gaps[(changes * 50 - 1) / 100], gaps[(changes * 95 - 1) / 100],
           gaps[(changes * 99 - 1) / 100]);
  }
  return 0;
}

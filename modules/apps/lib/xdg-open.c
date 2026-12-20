#define _GNU_SOURCE

#include <gio/gio.h>
#include <gio/gunixfdlist.h>

#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#define PORTAL_NAME "org.freedesktop.portal.Desktop"
#define PORTAL_PATH "/org/freedesktop/portal/desktop"
#define OPEN_URI_IFACE "org.freedesktop.portal.OpenURI"

static GVariant *empty_options(void) {
  GVariantBuilder builder;
  g_variant_builder_init(&builder, G_VARIANT_TYPE_VARDICT);
  return g_variant_builder_end(&builder);
}

static gboolean open_uri(GDBusConnection *bus, const gchar *uri, GError **error) {
  GVariant *reply = g_dbus_connection_call_sync(
      bus, PORTAL_NAME, PORTAL_PATH, OPEN_URI_IFACE, "OpenURI",
      g_variant_new("(ss@a{sv})", "", uri, empty_options()),
      G_VARIANT_TYPE("(o)"), G_DBUS_CALL_FLAGS_NONE, 30000, NULL, error);
  if (reply == NULL)
    return FALSE;
  g_variant_unref(reply);
  return TRUE;
}

static gboolean open_file(GDBusConnection *bus, const gchar *path, GError **error) {
  int fd = open(path, O_RDONLY | O_CLOEXEC);
  if (fd < 0) {
    g_set_error(error, G_IO_ERROR, g_io_error_from_errno(errno),
                "cannot open local file: %s", g_strerror(errno));
    return FALSE;
  }

  struct stat info;
  if (fstat(fd, &info) < 0) {
    int saved_errno = errno;
    close(fd);
    g_set_error(error, G_IO_ERROR, g_io_error_from_errno(saved_errno),
                "cannot inspect local file: %s", g_strerror(saved_errno));
    return FALSE;
  }
  if (!S_ISREG(info.st_mode) && !S_ISDIR(info.st_mode)) {
    close(fd);
    g_set_error_literal(error, G_IO_ERROR, G_IO_ERROR_INVALID_ARGUMENT,
                        "local path must refer to a regular file or directory");
    return FALSE;
  }

  GUnixFDList *fd_list = g_unix_fd_list_new();
  int handle = g_unix_fd_list_append(fd_list, fd, error);
  close(fd);
  if (handle < 0) {
    g_object_unref(fd_list);
    return FALSE;
  }

  GVariant *reply = g_dbus_connection_call_with_unix_fd_list_sync(
      bus, PORTAL_NAME, PORTAL_PATH, OPEN_URI_IFACE, "OpenFile",
      g_variant_new("(sh@a{sv})", "", handle, empty_options()),
      G_VARIANT_TYPE("(o)"), G_DBUS_CALL_FLAGS_NONE, 30000, fd_list,
      NULL, NULL, error);
  g_object_unref(fd_list);
  if (reply == NULL)
    return FALSE;
  g_variant_unref(reply);
  return TRUE;
}

static gboolean open_argument(GDBusConnection *bus, const gchar *argument,
                              GError **error) {
  if (strchr(argument, '\n') != NULL || strchr(argument, '\r') != NULL) {
    g_set_error_literal(error, G_IO_ERROR, G_IO_ERROR_INVALID_ARGUMENT,
                        "URI or path contains a line break");
    return FALSE;
  }

  gchar *scheme = g_uri_parse_scheme(argument);
  if (scheme != NULL && g_ascii_strcasecmp(scheme, "file") != 0) {
    gboolean result = open_uri(bus, argument, error);
    g_free(scheme);
    return result;
  }

  gchar *path = NULL;
  if (scheme != NULL) {
    gchar *hostname = NULL;
    path = g_filename_from_uri(argument, &hostname, error);
    if (path != NULL && hostname != NULL && hostname[0] != '\0' &&
        g_ascii_strcasecmp(hostname, "localhost") != 0) {
      g_set_error(error, G_IO_ERROR, G_IO_ERROR_INVALID_ARGUMENT,
                  "remote file URI host is not supported: %s", hostname);
      g_clear_pointer(&path, g_free);
    }
    g_free(hostname);
    g_free(scheme);
  } else {
    path = g_canonicalize_filename(argument, NULL);
  }

  if (path == NULL)
    return FALSE;
  gboolean result = open_file(bus, path, error);
  g_free(path);
  return result;
}

int main(int argc, char **argv) {
  if (argc == 2 && (strcmp(argv[1], "--help") == 0 ||
                    strcmp(argv[1], "-h") == 0)) {
    puts("Usage: xdg-open URI|FILE [URI|FILE ...]");
    return 0;
  }

  int first = 1;
  if (first < argc && strcmp(argv[first], "--") == 0)
    first++;
  if (first == argc) {
    fputs("xdg-open: expected at least one URI or file path\n", stderr);
    return 2;
  }

  GError *error = NULL;
  GDBusConnection *bus = g_bus_get_sync(G_BUS_TYPE_SESSION, NULL, &error);
  if (bus == NULL) {
    fprintf(stderr, "xdg-open: cannot connect to the desktop session: %s\n",
            error->message);
    g_error_free(error);
    return 1;
  }

  int status = 0;
  for (int i = first; i < argc; i++) {
    if (!open_argument(bus, argv[i], &error)) {
      fprintf(stderr, "xdg-open: %s\n", error->message);
      g_clear_error(&error);
      status = 1;
      break;
    }
  }

  g_object_unref(bus);
  return status;
}

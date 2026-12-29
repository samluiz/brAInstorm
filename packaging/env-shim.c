/*
 * Linked into brainstorm-ui only, inside the AppImage.
 *
 * The bundled GTK needs a few environment variables that point into the AppImage, but
 * the programs the UI starts (the daemon, which runs the host's pipewire and pw-link,
 * and the Claude and ChatGPT apps) must see the user's environment. So the variables
 * are set here, from inside the process, and every exec or spawn gets the old values
 * back. A variable the application changed itself in the meantime is left alone.
 */
#define _GNU_SOURCE
#include <alloca.h>
#include <dlfcn.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define COUNT 5

static struct {
    const char *name;
    char *ours;     /* "NAME=value" as we set it */
    char *original; /* "NAME=value" as we found it, or NULL if unset */
} managed[COUNT];

/* Set by the AppImage runtime; they describe this AppImage, not the children. */
static const char *const runtime_names[] = {"APPDIR=", "APPIMAGE=", "ARGV0=", "OWD="};

static char *entry(const char *name, const char *value)
{
    char *text = NULL;
    if (value == NULL || asprintf(&text, "%s=%s", name, value) < 0)
        return NULL;
    return text;
}

static void set(int i, const char *name, const char *value)
{
    managed[i].name = name;
    managed[i].original = entry(name, getenv(name));
    managed[i].ours = entry(name, value);
    setenv(name, value, 1);
}

__attribute__((constructor)) static void setup(void)
{
    Dl_info info;
    char root[4096], value[8192];
    if (!dladdr((void *)setup, &info) || !info.dli_fname ||
        !realpath(info.dli_fname, root))
        return;
    /* <root>/usr/lib/libbrainstorm-env.so */
    for (int i = 0; i < 3; i++) {
        char *slash = strrchr(root, '/');
        if (!slash)
            return;
        *slash = '\0';
    }

    snprintf(value, sizeof value, "%s/usr/share/brainstorm/loaders.cache", root);
    set(0, "GDK_PIXBUF_MODULE_FILE", value);

    /* The host's GIO modules may be built against a newer GLib than ours. */
    snprintf(value, sizeof value, "%s/usr/share/brainstorm/no-gio-modules", root);
    set(1, "GIO_MODULE_DIR", value);

    /* Ours last: the host's desktop files, themes and schemas win. */
    const char *dirs = getenv("XDG_DATA_DIRS");
    if (!dirs || !*dirs)
        dirs = "/usr/local/share:/usr/share";
    snprintf(value, sizeof value, "%s:%s/usr/share", dirs, root);
    set(2, "XDG_DATA_DIRS", value);

    /* Without the dconf module, fonts and cursor have to come from the portal. */
    const char *debug = getenv("GDK_DEBUG");
    if (debug && *debug)
        snprintf(value, sizeof value, "%s,portals", debug);
    else
        snprintf(value, sizeof value, "portals");
    set(3, "GDK_DEBUG", value);

    /* GIO opens apps through this helper; its built-in path exists on Debian only. */
    snprintf(value, sizeof value, "%s/usr/libexec/gio-launch-desktop", root);
    set(4, "GIO_LAUNCH_DESKTOP", value);
}

static size_t length(char *const envp[])
{
    size_t n = 0;
    while (envp && envp[n])
        n++;
    return n;
}

/* No allocation: this may run between fork and exec. `out` holds length(envp) + 1. */
static char **restore(char *const envp[], char **out)
{
    size_t n = 0;
    for (size_t i = 0; envp && envp[i]; i++) {
        char *item = envp[i];
        for (size_t k = 0; item && k < sizeof runtime_names / sizeof *runtime_names; k++)
            if (strncmp(item, runtime_names[k], strlen(runtime_names[k])) == 0)
                item = NULL;
        for (int k = 0; item && k < COUNT; k++)
            if (managed[k].ours && strcmp(item, managed[k].ours) == 0) {
                item = managed[k].original;
                break;
            }
        if (item)
            out[n++] = item;
    }
    out[n] = NULL;
    return out;
}

/* alloca must not appear inside an argument list, hence a declaration. */
#define RESTORE(out, envp)                                                \
    char **out = alloca((length(envp) + 1) * sizeof *out);                \
    restore((envp), out)
#define REAL(name) ((__typeof__(&name))dlsym(RTLD_NEXT, #name))

int execve(const char *path, char *const argv[], char *const envp[])
{
    RESTORE(env, envp);
    return REAL(execve)(path, argv, env);
}

int execv(const char *path, char *const argv[])
{
    RESTORE(env, environ);
    return REAL(execve)(path, argv, env);
}

int execvpe(const char *file, char *const argv[], char *const envp[])
{
    RESTORE(env, envp);
    return REAL(execvpe)(file, argv, env);
}

int execvp(const char *file, char *const argv[])
{
    RESTORE(env, environ);
    return REAL(execvpe)(file, argv, env);
}

int fexecve(int fd, char *const argv[], char *const envp[])
{
    RESTORE(env, envp);
    return REAL(fexecve)(fd, argv, env);
}

int posix_spawn(pid_t *pid, const char *path, const posix_spawn_file_actions_t *actions,
                const posix_spawnattr_t *attr, char *const argv[], char *const envp[])
{
    RESTORE(env, (envp ? envp : environ));
    return REAL(posix_spawn)(pid, path, actions, attr, argv,
                             env);
}

int posix_spawnp(pid_t *pid, const char *file, const posix_spawn_file_actions_t *actions,
                 const posix_spawnattr_t *attr, char *const argv[], char *const envp[])
{
    RESTORE(env, (envp ? envp : environ));
    return REAL(posix_spawnp)(pid, file, actions, attr, argv,
                              env);
}

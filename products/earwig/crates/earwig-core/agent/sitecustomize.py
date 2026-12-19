# earwig: loaded because earwig started this program with its agent
# directory first on PYTHONPATH. It runs the sitecustomize that would
# otherwise have run, then (only when EARWIG_AGENT_SOCK is set) connects
# the earwig agent. Everything is guarded: nothing here may break or
# change the program, and nothing happens when earwig is gone.
import os as _ew_os
import sys as _ew_sys


def _ew_reexec_for_interposer():
    """Started through a macOS-protected launcher (/bin/sh, /usr/bin/env),
    which drops DYLD_INSERT_LIBRARIES: start this interpreter again, same
    pid, arguments and environment plus the interposer, before any of the
    program's code has run. At most once per process."""
    try:
        env = _ew_os.environ
        lib = env.get("EARWIG_IP_DYLIB")
        if not lib or _ew_sys.platform != "darwin":
            return
        current = env.get("DYLD_INSERT_LIBRARIES", "")
        if lib in current.split(":"):
            return
        pid = str(_ew_os.getpid())
        if env.get("EARWIG_IP_REEXEC") == pid:
            return
        argv = getattr(_ew_sys, "orig_argv", None)
        exe = _ew_sys.executable
        if not argv or not exe or _ew_sys.flags.ignore_environment or _ew_sys.flags.isolated:
            return
        names = (_ew_os.path.basename(exe).lower(), _ew_os.path.basename(argv[0]).lower())
        if not all(n.startswith(("python", "pypy")) for n in names):
            return  # embedded interpreter: leave it alone
        real = _ew_os.path.realpath(exe)
        if real.startswith(("/usr/", "/bin/", "/sbin/", "/System/")) and not real.startswith("/usr/local/"):
            return  # protected: it would drop the variable again
        if not _ew_os.path.isfile(lib) or not _ew_os.access(exe, _ew_os.X_OK):
            return
        new = dict(env)
        new["DYLD_INSERT_LIBRARIES"] = lib + (":" + current if current else "")
        new["EARWIG_IP_REEXEC"] = pid
        try:
            _ew_sys.stdout.flush()
            _ew_sys.stderr.flush()
        except Exception:
            pass
        _ew_os.execve(exe, list(argv), new)
    except Exception:
        return


def _ew_chain():
    """Run the next sitecustomize on sys.path, as Python would have."""
    try:
        import importlib.machinery
        import importlib.util

        here = _ew_os.path.dirname(_ew_os.path.abspath(__file__))
        paths = []
        for p in _ew_sys.path:
            try:
                if _ew_os.path.abspath(p or _ew_os.getcwd()) != here:
                    paths.append(p)
            except Exception:
                paths.append(p)
        spec = importlib.machinery.PathFinder.find_spec("sitecustomize", paths)
        if spec is None or spec.loader is None:
            return
        if spec.origin and _ew_os.path.abspath(spec.origin) == _ew_os.path.abspath(__file__):
            return
        mod = importlib.util.module_from_spec(spec)
        _ew_sys.modules["sitecustomize"] = mod
        spec.loader.exec_module(mod)
    except Exception:
        # The other sitecustomize failing is reported the way Python
        # reports it (an "Error in sitecustomize" line), not swallowed.
        import traceback

        _ew_sys.stderr.write("Error in sitecustomize; set PYTHONVERBOSE for traceback:\n")
        traceback.print_exc()


_ew_reexec_for_interposer()
_ew_chain()

if _ew_os.environ.get("EARWIG_AGENT_SOCK"):
    try:
        import earwig_agent as _ew_agent

        _ew_agent.start()
    except Exception:
        pass

"""Write an owner-only snapshot for one agent and publisher."""
import json
import os
from pathlib import Path
import stat
import tempfile


def publish(path, data):
    directory = path.parent.lstat()
    if (not stat.S_ISDIR(directory.st_mode) or directory.st_uid != os.getuid()
            or directory.st_mode & 0o077):
        raise ValueError("Use a private output directory")
    if path.is_symlink():
        raise ValueError("Use a dedicated report file")
    if path.exists():
        info = path.lstat()
        if (not stat.S_ISREG(info.st_mode) or info.st_size > 1024 * 1024
                or info.st_uid != os.getuid() or info.st_mode & 0o077):
            raise ValueError("Use an owned private report file")
        previous = json.loads(path.read_bytes())
        if previous.get("publisher") != data["publisher"] or previous.get("agent") != data["agent"]:
            raise ValueError("Refusing to replace an unrelated file")
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as output:
        tmp = Path(output.name)
        try:
            json.dump(data, output, allow_nan=False)
            output.close()
            tmp.replace(path)
        finally:
            tmp.unlink(missing_ok=True)

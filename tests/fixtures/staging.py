"""Keep fixture generation private until the validated corpus can be published."""
from pathlib import Path
import os
import shutil
import tempfile
import sys


def checked_work(root, create=False):
    root = Path(root).resolve(strict=True)
    if root == Path(root.anchor) or not root.is_dir():
        raise ValueError("invalid fixture repository root")
    work = root / ".work"
    tmp = work / "tmp"
    for p in (work, tmp):
        if p.is_symlink():
            raise ValueError(f"refusing symlink fixture workspace: {p}")
        if create:
            p.mkdir(exist_ok=True)
        if not p.is_dir():
            raise ValueError(f"invalid fixture workspace: {p}")
    return work, tmp


def make_stage(root):
    work, tmp = checked_work(root, create=True)
    active = work / "fixtures"
    if active.is_symlink() or (active.exists() and not active.is_dir()):
        raise ValueError("unsafe active fixture path")
    stage = Path(tempfile.mkdtemp(prefix="fixtures-gen.", dir=tmp))
    (stage / "fixtures").mkdir()
    (stage / "tmp").mkdir()
    return stage


def checked_stage(root, stage):
    work, tmp = checked_work(root)
    stage = Path(stage)
    if stage.parent != tmp or not stage.name.startswith("fixtures-gen.") or stage.is_symlink() or not stage.is_dir():
        raise ValueError("invalid fixture stage")
    return work, stage


def publish(root, stage):
    work, stage = checked_stage(root, stage)
    active = work / "fixtures"
    candidate = stage / "fixtures"
    previous = stage / "previous-fixtures"
    manifest = candidate / "manifest.json"
    if candidate.is_symlink() or not candidate.is_dir() or manifest.is_symlink() or not manifest.is_file():
        raise ValueError("missing validated fixture directory/manifest")
    if active.is_symlink() or (active.exists() and not active.is_dir()) or os.path.lexists(previous):
        raise ValueError("unsafe active fixture or backup path")
    had_old = active.exists()
    if had_old:
        active.rename(previous)
    try:
        candidate.rename(active)
    except OSError as publication_error:
        if had_old:
            try:
                previous.rename(active)
            except OSError as restore_error:
                raise RuntimeError(f"fixture publication failed; previous corpus retained at {previous}; restore failed: {restore_error}") from publication_error
        raise
    return active


def cleanup(root, stage, published=False):
    work, stage = checked_stage(root, stage)
    # After a failed rollback this is the only copy of the old corpus.
    if not published and os.path.lexists(stage / "previous-fixtures"):
        return False
    shutil.rmtree(stage)
    return True


def main(argv):
    try:
        if len(argv) < 2:
            raise ValueError("invalid fixture staging command")
        command, root, *args = argv
        if command == "create" and not args:
            print(make_stage(root))
        elif command == "publish" and len(args) == 1:
            publish(root, args[0])
        elif command == "cleanup" and len(args) == 2 and args[1] in ("0", "1"):
            if not cleanup(root, args[0], published=args[1] == "1"):
                raise RuntimeError(f"fixture backup path retained at {args[0]}/previous-fixtures")
        else:
            raise ValueError("invalid fixture staging command")
    except (OSError, ValueError, RuntimeError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

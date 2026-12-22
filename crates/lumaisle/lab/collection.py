"""Versioned, portable photo collections. SQLite stores projects and paths, never original pixels."""
import json
from pathlib import Path
import sqlite3

APP_ID = 0x4C554D41
SCHEMA = 1
LIMIT = 32 * 1024 * 1024


def save(req):
    output = Path(req["out"])
    with output.open("xb"):
        pass
    db = sqlite3.connect(output)
    try:
        with db:
            db.execute(f"PRAGMA application_id={APP_ID}")
            db.execute(f"PRAGMA user_version={SCHEMA}")
            db.execute("CREATE TABLE photos (position INTEGER PRIMARY KEY, source TEXT NOT NULL,"
                       " relative_path TEXT, rating INTEGER, variant INTEGER, project TEXT NOT NULL)")
            db.execute("CREATE INDEX photos_path ON photos(source,variant)")
            db.execute("CREATE INDEX photos_rating ON photos(rating)")
            count = 0
            with open(req["records"], encoding="utf8") as stream:
                for record in stream:
                    if len(record.encode("utf8")) > LIMIT:
                        raise ValueError("有单张工程超过 32 MiB，请单独保存")
                    p = json.loads(record)
                    path = Path(p["source"])
                    if not path.is_absolute() or str(path).startswith(("\\\\", "//")):
                        raise ValueError("本机目录仅支持磁盘绝对路径")
                    rel = path.relative_to(req["base"]) if req.get("base") else None
                    db.execute("INSERT INTO photos VALUES (?,?,?,?,?,?)",
                               (count + 1, str(path), str(rel) if rel else None,
                                p.get("rating", 0), p.get("variant", 0), record.strip()))
                    count += 1
            if count == 0:
                raise ValueError("没有可保存的照片")
        return {"count": count}
    finally:
        db.close()


def page(req):
    path = Path(req["catalog"])
    if path.suffix.lower() != ".lumalib" or not path.is_file():
        raise ValueError("未找到光屿目录文件")
    if any(Path(str(path) + x).exists() for x in ("-wal", "-journal")):
        raise ValueError("请使用已完整关闭的目录副本")
    dest = Path(req["records"])
    root = Path(req["root"]).resolve(strict=True) if req.get("root") else None
    if root and not root.is_dir():
        raise ValueError("请选择原片根目录")
    db = sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True)
    try:
        db.execute("PRAGMA query_only=ON")
        db.execute("PRAGMA trusted_schema=OFF")
        db.setlimit(sqlite3.SQLITE_LIMIT_LENGTH, LIMIT + 65536)
        if (db.execute("PRAGMA application_id").fetchone()[0] != APP_ID or
                db.execute("PRAGMA user_version").fetchone()[0] != SCHEMA):
            raise ValueError("无法识别的光屿目录版本")
        if not db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='photos'"
                          " AND sql NOT LIKE 'CREATE VIRTUAL%'").fetchone():
            raise ValueError("缺少光屿照片表")
        offset = max(0, int(req.get("offset", 0)))
        limit = min(500, max(1, int(req.get("limit", 60))))
        total = db.execute("SELECT COUNT(*) FROM photos").fetchone()[0]
        query = db.execute("SELECT source,relative_path,project FROM photos"
                           " ORDER BY position LIMIT ? OFFSET ?", (limit, offset))
        skipped = missing = seen = 0
        with dest.open("x", encoding="utf8") as stream:
            for source, rel, text in query:
                if stream.tell() + len(text.encode("utf8")) > 96 * 1024 * 1024:
                    if not seen:
                        raise ValueError("目录单页过大")
                    break
                seen += 1
                target = Path(source)
                if root:
                    if not rel or Path(rel).anchor or ".." in Path(rel).parts or ":" in rel:
                        skipped += 1
                        continue
                    target = (root / rel).resolve()
                    if not target.is_relative_to(root):
                        skipped += 1
                        continue
                if not target.is_absolute() or str(target).startswith(("\\\\", "//")):
                    skipped += 1
                    continue
                if not target.is_file():
                    missing += 1
                    continue
                p = json.loads(text)
                if Path(p["source"]) != Path(source) or p.get("version") != 1:
                    skipped += 1
                    continue
                p["source"] = str(target)
                stream.write(json.dumps(p, ensure_ascii=False, separators=(",", ":"), allow_nan=False) + "\n")
        return dict(total=total, offset=offset, page=seen, skipped=skipped,
                    missing=missing, projects=[], warnings=0)
    finally:
        db.close()

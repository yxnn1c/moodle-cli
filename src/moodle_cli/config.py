"""Configuration, session cookie, and optional credential persistence."""

from __future__ import annotations

import json
import os
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

from pydantic import BaseModel, Field

class AppConfig(BaseModel):
    base_url: str = ""
    username: str | None = None
    save_password: bool = False


class StoredSession(BaseModel):
    base_url: str
    username: str | None = None
    sesskey: str | None = None
    user_id: int | None = None
    fullname: str | None = None
    site_name: str | None = None
    cookies: dict[str, str] = Field(default_factory=dict)
    updated_at: str = Field(
        default_factory=lambda: datetime.now(timezone.utc).isoformat()
    )


def get_config_dir() -> Path:
    raw = os.environ.get("MOODLE_CLI_CONFIG_DIR")
    if raw:
        path = Path(raw).expanduser()
    else:
        xdg = os.environ.get("XDG_CONFIG_HOME")
        base = Path(xdg).expanduser() if xdg else Path.home() / ".config"
        path = base / "moodle-cli"
    path.mkdir(parents=True, exist_ok=True)
    try:
        os.chmod(path, 0o700)
    except OSError:
        pass
    return path


def _write_private_json(path: Path, payload: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + ".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            json.dump(payload, fh, indent=2, ensure_ascii=False)
            fh.write("\n")
    except Exception:
        try:
            tmp.unlink(missing_ok=True)
        except OSError:
            pass
        raise
    os.replace(tmp, path)
    try:
        os.chmod(path, 0o600)
    except OSError:
        pass


def _read_json(path: Path) -> dict[str, Any] | None:
    if not path.exists():
        return None
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return None


def normalize_base_url(url: str) -> str:
    url = url.strip().rstrip("/")
    if not url:
        return ""
    if not url.startswith(("http://", "https://")):
        url = "https://" + url
    return url


def load_config() -> AppConfig:
    path = get_config_dir() / "config.json"
    data = _read_json(path) or {}
    cfg = AppConfig.model_validate(data)
    env_url = os.environ.get("MOODLE_URL")
    env_user = os.environ.get("MOODLE_USERNAME")
    if env_url:
        cfg.base_url = normalize_base_url(env_url)
    else:
        cfg.base_url = normalize_base_url(cfg.base_url)
    if env_user:
        cfg.username = env_user.strip()
    return cfg


def save_config(cfg: AppConfig) -> Path:
    cfg.base_url = normalize_base_url(cfg.base_url)
    path = get_config_dir() / "config.json"
    _write_private_json(path, cfg.model_dump())
    return path


def load_session() -> StoredSession | None:
    path = get_config_dir() / "session.json"
    data = _read_json(path)
    if not data:
        return None
    try:
        return StoredSession.model_validate(data)
    except Exception:
        return None


def save_session(session: StoredSession) -> Path:
    session.updated_at = datetime.now(timezone.utc).isoformat()
    path = get_config_dir() / "session.json"
    _write_private_json(path, session.model_dump())
    return path


def clear_session() -> None:
    for filename in ("session.json", "credentials.json"):
        path = get_config_dir() / filename
        try:
            path.unlink(missing_ok=True)
        except OSError:
            pass


def load_password() -> str | None:
    env_pw = os.environ.get("MOODLE_PASSWORD")
    if env_pw:
        return env_pw
    path = get_config_dir() / "credentials.json"
    data = _read_json(path)
    if data and isinstance(data.get("password"), str):
        return data["password"]
    return None


def save_password(password: str) -> Path:
    path = get_config_dir() / "credentials.json"
    _write_private_json(path, {"password": password})
    return path


def clear_password() -> None:
    path = get_config_dir() / "credentials.json"
    try:
        path.unlink(missing_ok=True)
    except OSError:
        pass


def default_download_dir() -> Path:
    """Resolve the standard OS Downloads directory.

    Respects `MOODLE_DOWNLOAD_DIR`, then XDG `XDG_DOWNLOAD_DIR` from user-dirs.dirs,
    then falls back to `~/Downloads`.
    """
    custom = os.environ.get("MOODLE_DOWNLOAD_DIR", "").strip()
    if custom:
        return Path(custom).expanduser()

    xdg_config = os.environ.get("XDG_CONFIG_HOME", "").strip()
    config_base = Path(xdg_config).expanduser() if xdg_config else Path.home() / ".config"
    dirs_file = config_base / "user-dirs.dirs"
    try:
        for line in dirs_file.read_text(encoding="utf-8").splitlines():
            stripped = line.strip()
            if not stripped.startswith("XDG_DOWNLOAD_DIR="):
                continue
            raw = stripped.split("=", 1)[1].strip().strip('"').strip("'")
            home = str(Path.home())
            raw = raw.replace("$HOME", home).replace("${HOME}", home)
            if raw and raw != "$HOME/":
                return Path(raw).expanduser()
    except OSError:
        pass
    return Path.home() / "Downloads"

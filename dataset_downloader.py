# THIS CODE IS AI-GENERATED.

import json
import time
from pathlib import Path

import requests
from requests.adapters import HTTPAdapter
from urllib3.util.retry import Retry

BASE_URL = "https://replay.pokemonshowdown.com"
FORMAT = "gen5randombattle"
OUTPUT_DIR = Path("dataset")

REQUEST_DELAY = 0.0

OUTPUT_DIR.mkdir(parents=True, exist_ok=True)

CURSOR_FILE = OUTPUT_DIR / ".download_cursor"


def load_cursor():
    if not CURSOR_FILE.exists():
        return None
    try:
        return CURSOR_FILE.read_text(encoding="utf-8").strip() or None
    except OSError:
        return None


def save_cursor(value):
    try:
        CURSOR_FILE.write_text(str(value), encoding="utf-8")
    except OSError:
        pass


session = requests.Session()

retry = Retry(
    total=5,
    backoff_factor=1,
    status_forcelist=[429, 500, 502, 503, 504],
    allowed_methods=["GET"],
)

session.mount("https://", HTTPAdapter(max_retries=retry))
session.headers.update({
    "User-Agent": "PokemonBotResearch/1.0"
})


def get_json(url, params=None):
    response = session.get(
        url,
        params=params,
        timeout=30,
    )
    response.raise_for_status()
    return response.json()


def is_file_valid(path):
    return path.exists() and path.stat().st_size > 0


def download_logs(replay_id):
    path = OUTPUT_DIR / f"{replay_id}.txt"
    tmp_path = path.with_suffix(".txt.tmp")
    invalid_marker = OUTPUT_DIR / f"{replay_id}.invalid"

    if invalid_marker.exists():
        return "skipped"

    if is_file_valid(path):
        return "skipped"

    tmp_path.unlink(missing_ok=True)

    url = f"{BASE_URL}/{replay_id}.json"

    try:
        data = get_json(url)

        if not isinstance(data, dict) or not isinstance(data.get("log"), str):
            print(f"[INVALID] {replay_id}")
            (OUTPUT_DIR / f"{replay_id}.invalid").write_text("", encoding="utf-8")
            return "failed"

        tmp_path.write_text(
            data["log"],
            encoding="utf-8",
        )

        tmp_path.replace(path)

        return "downloaded"

    except (requests.RequestException, ValueError, OSError) as exc:
        print(f"[ERROR] {replay_id}: {exc}")
        tmp_path.unlink(missing_ok=True)
        return "failed"


def download():
    before = load_cursor()

    if before is not None:
        print(f"Resuming from cursor: {before}")
    else:
        print("No cursor found. Starting from page 1.")

    downloaded = 0
    skipped = 0
    failed = 0
    pages = 0

    try:
        while True:
            params = {"format": FORMAT}

            if before is not None:
                params["before"] = before

            print(f"\nFetching page {pages + 1}...")

            try:
                replays = get_json(
                    f"{BASE_URL}/search.json",
                    params=params,
                )

            except requests.RequestException as exc:
                print(f"[SEARCH ERROR] {exc}")
                break

            if not isinstance(replays, list) or not replays:
                print("No more replays.")
                break

            pages += 1

            has_more = len(replays) > 50

            for replay in replays:
                replay_id = replay.get("id")

                if not replay_id:
                    continue

                result = download_logs(replay_id)

                if result == "downloaded":
                    downloaded += 1
                    print(f"[DOWNLOADED] {replay_id}")

                elif result == "skipped":
                    skipped += 1

                else:
                    failed += 1

                time.sleep(REQUEST_DELAY)

            print(
                f"Page {pages} complete | "
                f"Downloaded: {downloaded} | "
                f"Skipped: {skipped} | "
                f"Failed: {failed}"
            )

            if not has_more:
                print("\nReached the end of available results.")
                break

            next_before = replays[-1].get("uploadtime")

            if next_before is None or next_before == before:
                print("Pagination stopped: invalid or repeated cursor.")
                break

            before = next_before
            save_cursor(before)

            time.sleep(REQUEST_DELAY)

    except KeyboardInterrupt:
        print("\n\n[INTERRUPTED] Stopping safely...")

    finally:
        session.close()

        print("\n")
        print(f"New downloads: {downloaded}")
        print(f"Skipped:       {skipped}")
        print(f"Failed:        {failed}")
        print(f"Pages visited: {pages}")
        print(f"Output:        {OUTPUT_DIR.resolve()}")


if __name__ == "__main__":
    download()

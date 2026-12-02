#!/usr/bin/env python3
"""Build a release-pinned, SHA-256-sealed local capability discovery index for flybase-mcp.

Produces a read-only directory containing:
  - catalog.json          (normalized capability cards sorted by key)
  - vectors.f32           (optional: row-major little-endian float32 L2-normalized embeddings)
  - model/model_optimized.onnx + model/tokenizer.json  (when vectors are built)
  - manifest.json         (schema version, release, model, dimensions, fusion parameters, SHA-256s)

Supports two modes:
  1. Full hybrid mode (--embed-onnx --onnx-model <path> --tokenizer <path>), computing document
     vectors directly with the exact ONNX model and tokenizer being sealed (zero network downloads).
  2. Lexical-only fixture mode (omit --embed-onnx and model paths for lightweight CI test fixtures).
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import shutil
import struct
import sys
import tempfile
from pathlib import Path

SCHEMA_VERSION = 1
MAX_TOKEN_LEN = 512
MAX_CARD_JSON_BYTES = 16 * 1024


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def render_document(card: dict) -> str:
    parts = [
        card["title"],
        card["description"],
    ]
    if card.get("topics"):
        parts.append(f"Topics: {', '.join(card['topics'])}")
    parts.extend(
        [
            f"Applies to: {card['input_scope']}",
            f"Tool: {card['tool']}",
            f"Selector: {card['key']}",
        ]
    )
    return "\n".join(parts)


def _require_nonempty_str(raw: dict, field: str, ctx: str) -> str:
    val = raw.get(field)
    if not isinstance(val, str):
        raise ValueError(f"field {field!r} must be a string for {ctx}")
    cleaned = val.strip()
    if not cleaned:
        raise ValueError(f"field {field!r} must be non-empty for {ctx}")
    return cleaned


def _optional_str(raw: dict, *fields: str, ctx: str) -> str:
    for f in fields:
        if f in raw and raw[f] is not None:
            val = raw[f]
            if not isinstance(val, str):
                raise ValueError(f"field {f!r} must be a string for {ctx}")
            return val.strip()
    return ""


def normalize_card(raw: dict) -> dict:
    if not isinstance(raw, dict):
        raise ValueError("each catalog entry must be a JSON object")
    ctx = repr(raw.get("key"))
    key = _require_nonempty_str(raw, "key", ctx)
    title = _require_nonempty_str(raw, "title", key)
    category = _require_nonempty_str(raw, "category", key)
    tool = _require_nonempty_str(raw, "tool", key)
    description = _require_nonempty_str(raw, "description", key)

    selectors = raw.get("selectors", {})
    if isinstance(selectors, str):
        selectors = json.loads(selectors)
    if not isinstance(selectors, dict):
        raise ValueError(f"selectors must be an object for {key!r}")

    input_scope = _optional_str(raw, "input_scope", "inputScope", ctx=key)
    shape = _optional_str(raw, "shape", ctx=key)
    topics = raw.get("topics")
    if topics is None:
        topics = []
    if not isinstance(topics, list) or not all(isinstance(t, str) for t in topics):
        raise ValueError(f"topics must be a list of strings for {key!r}")

    card = {
        "key": key,
        "title": title,
        "category": category,
        "tool": tool,
        "selectors": selectors,
        "input_scope": input_scope,
        "description": description,
        "topics": [t.strip() for t in topics if t.strip()],
        "shape": shape,
    }
    encoded_len = len(json.dumps(card, sort_keys=True, allow_nan=False).encode("utf-8"))
    if encoded_len > MAX_CARD_JSON_BYTES:
        raise ValueError(
            f"capability card {key!r} serialized size {encoded_len} exceeds limit {MAX_CARD_JSON_BYTES}"
        )
    return card


def validate_cards(cards: list[dict], expected_tools: set[str] | None) -> None:
    if not cards:
        raise ValueError("catalog must contain at least one capability card")
    seen_keys: set[str] = set()
    covered_tools: set[str] = set()
    for card in cards:
        key = card["key"]
        if key in seen_keys:
            raise ValueError(f"duplicate capability key: {key}")
        seen_keys.add(key)
        tool = card["tool"]
        if tool == "find_capabilities":
            raise ValueError(f"capability card {key} must not recommend find_capabilities")
        if expected_tools is not None and tool not in expected_tools:
            raise ValueError(f"capability card {key} references unregistered tool {tool}")
        covered_tools.add(tool)
    if expected_tools is not None:
        missing = sorted(
            t
            for t in expected_tools
            if t not in ("find_capabilities", "get_help") and t not in covered_tools
        )
        if missing:
            raise ValueError(
                f"capability catalog missing coverage for tool(s): {', '.join(missing)}"
            )


def validate_parameters(release: str, alpha: float, min_cosine_threshold: float) -> None:
    if not isinstance(release, str) or not release.strip():
        raise ValueError("release must be a non-empty string")
    if not math.isfinite(alpha) or not (0.0 <= alpha <= 1.0):
        raise ValueError(f"alpha must be finite and in [0.0, 1.0], got {alpha!r}")
    if not math.isfinite(min_cosine_threshold) or not (-1.0 <= min_cosine_threshold <= 1.0):
        raise ValueError(
            f"min_cosine_threshold must be finite and in [-1.0, 1.0], got {min_cosine_threshold!r}"
        )


def pack_normalized_f32(rows: list[list[float]], dim: int) -> bytes:
    if dim <= 0:
        raise ValueError(f"embedding dim must be > 0, got {dim}")
    buf = bytearray(len(rows) * dim * 4)
    offset = 0
    for idx, vec in enumerate(rows):
        if len(vec) != dim:
            raise ValueError(f"vector {idx} has length {len(vec)}, expected {dim}")
        floats: list[float] = []
        for x in vec:
            fx = float(x)
            if not math.isfinite(fx):
                raise ValueError(f"non-finite float in vector {idx}")
            floats.append(fx)
        # Scale by max_abs before hypot so extreme finite float64 values (e.g. 5e-324 or 1.6e308)
        # never underflow to zero or overflow to infinity.
        max_abs = max(abs(fx) for fx in floats)
        if not math.isfinite(max_abs) or max_abs == 0.0:
            raise ValueError(f"zero-norm vector at index {idx}")
        scaled = [fx / max_abs for fx in floats]
        norm = math.hypot(*scaled)
        if not math.isfinite(norm) or norm == 0.0:
            raise ValueError(f"zero-norm vector at index {idx}")
        for sx in scaled:
            normed = sx / norm
            if not math.isfinite(normed):
                raise ValueError(f"non-finite normalized component in vector {idx}")
            struct.pack_into("<f", buf, offset, normed)
            offset += 4
    return bytes(buf)


def embed_documents_with_onnx(
    docs: list[str],
    onnx_model: Path,
    tokenizer_json: Path,
    batch_size: int = 8,
    threads: int = 4,
) -> list[list[float]]:
    """Compute CLS-pooled L2-normalized document embeddings using the exact local ONNX model."""
    import numpy as np
    import onnxruntime as ort
    from tokenizers import Tokenizer

    tok = Tokenizer.from_file(str(tokenizer_json))
    tok.no_padding()
    tok.enable_truncation(max_length=MAX_TOKEN_LEN)

    sess_opts = ort.SessionOptions()
    sess_opts.intra_op_num_threads = threads
    sess_opts.enable_mem_pattern = False
    session = ort.InferenceSession(
        str(onnx_model),
        sess_options=sess_opts,
        providers=["CPUExecutionProvider"],
    )
    input_names = {inp.name for inp in session.get_inputs()}
    required_inputs = {"input_ids", "attention_mask", "token_type_ids"}
    missing_inputs = sorted(required_inputs - input_names)
    if missing_inputs:
        raise ValueError(
            f"ONNX model {onnx_model} is missing required input(s): {', '.join(missing_inputs)}"
        )
    output_names = [out.name for out in session.get_outputs()]
    out_name = "last_hidden_state" if "last_hidden_state" in output_names else output_names[0]

    vectors: list[list[float]] = []
    for start in range(0, len(docs), batch_size):
        batch_docs = docs[start : start + batch_size]
        encodings = tok.encode_batch(batch_docs)
        max_len = max(len(e.ids) for e in encodings)
        if max_len <= 0 or max_len > MAX_TOKEN_LEN:
            raise ValueError(f"unexpected batch sequence length {max_len}")
        bsz = len(encodings)
        input_ids = np.zeros((bsz, max_len), dtype=np.int64)
        attention_mask = np.zeros((bsz, max_len), dtype=np.int64)
        token_type_ids = np.zeros((bsz, max_len), dtype=np.int64)
        for row_idx, enc in enumerate(encodings):
            n = len(enc.ids)
            input_ids[row_idx, :n] = enc.ids
            attention_mask[row_idx, :n] = enc.attention_mask
            token_type_ids[row_idx, :n] = enc.type_ids

        feeds = {
            "input_ids": input_ids,
            "attention_mask": attention_mask,
            "token_type_ids": token_type_ids,
        }

        out = session.run([out_name], feeds)[0]
        if out.ndim != 3 or out.shape[0] != bsz or out.shape[1] < 1:
            raise ValueError(f"unexpected ONNX output shape {out.shape}")
        cls = out[:, 0, :].astype(np.float64)
        for row in cls:
            vectors.append(row.tolist())
    return vectors


def _chmod_published_tree(root: Path) -> None:
    """Make staged index dirs 0755 and files 0644 so unprivileged container UIDs can read mounts."""
    os.chmod(root, 0o755)
    for dirpath, dirnames, filenames in os.walk(root):
        os.chmod(dirpath, 0o755)
        for d in dirnames:
            os.chmod(Path(dirpath) / d, 0o755)
        for f in filenames:
            os.chmod(Path(dirpath) / f, 0o644)


def build_index(
    catalog_in: Path,
    out_dir: Path,
    release: str,
    model: str,
    alpha: float,
    min_cosine_threshold: float,
    expected_tools: set[str] | None = None,
    vectors_by_key: dict[str, list[float]] | None = None,
    embed_onnx: bool = False,
    onnx_model: Path | None = None,
    tokenizer_json: Path | None = None,
    batch_size: int = 8,
    threads: int = 4,
) -> dict:
    validate_parameters(release, alpha, min_cosine_threshold)

    if out_dir.exists():
        raise FileExistsError(
            f"output directory already exists: {out_dir} (publish each release build to a fresh path)"
        )

    raw_list = json.loads(catalog_in.read_text(encoding="utf-8"))
    if not isinstance(raw_list, list):
        raise ValueError("input catalog must be a JSON array")
    cards = sorted((normalize_card(item) for item in raw_list), key=lambda c: c["key"])
    validate_cards(cards, expected_tools)

    if embed_onnx and vectors_by_key is not None:
        raise ValueError("cannot specify both embed_onnx and precomputed vectors_by_key")

    has_any_vec = embed_onnx or any(
        x is not None for x in (vectors_by_key, onnx_model, tokenizer_json)
    )
    if has_any_vec:
        if onnx_model is None or tokenizer_json is None:
            raise ValueError("hybrid index requires --onnx-model and --tokenizer together")
        if not onnx_model.is_file():
            raise FileNotFoundError(f"ONNX model not found: {onnx_model}")
        if not tokenizer_json.is_file():
            raise FileNotFoundError(f"tokenizer.json not found: {tokenizer_json}")
        if not embed_onnx and vectors_by_key is None:
            raise ValueError("hybrid index requires either embed_onnx=True or vectors_by_key")

    catalog_bytes = (
        json.dumps(cards, indent=2, sort_keys=True, allow_nan=False) + "\n"
    ).encode("utf-8")

    out_dir.parent.mkdir(parents=True, exist_ok=True)
    stage_dir = Path(tempfile.mkdtemp(dir=out_dir.parent, prefix=f".{out_dir.name}.stage."))
    try:
        (stage_dir / "catalog.json").write_bytes(catalog_bytes)
        manifest: dict = {
            "schema_version": SCHEMA_VERSION,
            "release": release.strip(),
            "model": model,
            "dim": 0,
            "record_count": len(cards),
            "alpha": alpha,
            "min_cosine_threshold": min_cosine_threshold,
            "catalog_sha256": sha256_bytes(catalog_bytes),
        }

        if has_any_vec:
            assert onnx_model is not None and tokenizer_json is not None
            # Copy model and tokenizer into the stage first so embedding and SHA-256 sealing
            # operate on the exact immutable files that will be published.
            model_dir = stage_dir / "model"
            model_dir.mkdir(parents=True, exist_ok=True)
            dest_onnx = model_dir / "model_optimized.onnx"
            dest_tok = model_dir / "tokenizer.json"
            shutil.copyfile(onnx_model, dest_onnx)
            shutil.copyfile(tokenizer_json, dest_tok)

            if embed_onnx:
                docs = [render_document(c) for c in cards]
                ordered_vectors = embed_documents_with_onnx(
                    docs,
                    onnx_model=dest_onnx,
                    tokenizer_json=dest_tok,
                    batch_size=batch_size,
                    threads=threads,
                )
            else:
                assert vectors_by_key is not None
                card_keys = {c["key"] for c in cards}
                vec_keys = set(vectors_by_key.keys())
                if card_keys != vec_keys:
                    missing = sorted(card_keys - vec_keys)
                    extra = sorted(vec_keys - card_keys)
                    raise ValueError(
                        f"vectors_by_key mismatch: missing={missing[:5]} extra={extra[:5]}"
                    )
                ordered_vectors = [vectors_by_key[c["key"]] for c in cards]

            dim = len(ordered_vectors[0])
            vec_bytes = pack_normalized_f32(ordered_vectors, dim)
            (stage_dir / "vectors.f32").write_bytes(vec_bytes)

            manifest["dim"] = dim
            manifest["vectors_sha256"] = sha256_bytes(vec_bytes)
            manifest["onnx_sha256"] = sha256_file(dest_onnx)
            manifest["tokenizer_sha256"] = sha256_file(dest_tok)

        manifest_bytes = (
            json.dumps(manifest, indent=2, sort_keys=True, allow_nan=False) + "\n"
        ).encode("utf-8")
        (stage_dir / "manifest.json").write_bytes(manifest_bytes)
        _chmod_published_tree(stage_dir)
        os.rename(stage_dir, out_dir)
    except Exception:
        shutil.rmtree(stage_dir, ignore_errors=True)
        raise

    return manifest


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    p = argparse.ArgumentParser(description="Build sealed local capability discovery index")
    p.add_argument("--catalog", type=Path, required=True, help="Input catalog JSON array")
    p.add_argument("--out", type=Path, required=True, help="Output directory")
    p.add_argument("--release", required=True, help="FlyBase release tag (e.g. FB2026_03)")
    p.add_argument("--model", default="BAAI/bge-base-en-v1.5", help="Embedding model identifier")
    p.add_argument("--alpha", type=float, default=0.70, help="Hybrid vector fusion weight (0..1)")
    p.add_argument(
        "--min-cosine-threshold",
        type=float,
        default=0.56,
        help="Abstention cosine floor (-1..1)",
    )
    p.add_argument(
        "--expected-tools",
        help="Comma-separated registered MCP tool names to enforce coverage",
    )
    p.add_argument(
        "--embed-onnx",
        action="store_true",
        help="Compute document embeddings directly from --onnx-model and --tokenizer",
    )
    p.add_argument("--onnx-model", type=Path, help="Path to local model_optimized.onnx")
    p.add_argument("--tokenizer", type=Path, help="Path to local tokenizer.json")
    p.add_argument("--batch-size", type=int, default=8, help="Embedding batch size (default 8)")
    p.add_argument("--threads", type=int, default=4, help="ONNX Runtime intra-op threads")
    return p.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    expected_tools = (
        {t.strip() for t in args.expected_tools.split(",") if t.strip()}
        if args.expected_tools
        else None
    )
    manifest = build_index(
        catalog_in=args.catalog,
        out_dir=args.out,
        release=args.release,
        model=args.model,
        alpha=args.alpha,
        min_cosine_threshold=args.min_cosine_threshold,
        expected_tools=expected_tools,
        embed_onnx=args.embed_onnx,
        onnx_model=args.onnx_model,
        tokenizer_json=args.tokenizer,
        batch_size=args.batch_size,
        threads=args.threads,
    )
    print(json.dumps(manifest, indent=2, sort_keys=True, allow_nan=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())

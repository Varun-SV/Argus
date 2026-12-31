"""Lazy, validated embeddings. Inspecting a project never downloads a model."""

from __future__ import annotations

import hashlib
import math
import re
from typing import List, Optional
from urllib.parse import urlsplit

import requests

DEFAULT_URL = "http://localhost:11434"


def local_ollama_url(url: str) -> str:
    url = (url.strip() or DEFAULT_URL).rstrip("/")
    parts = urlsplit(url)
    if (parts.hostname not in {"127.0.0.1", "localhost", "::1"} or parts.scheme not in {"http", "https"}
            or parts.username is not None or parts.password is not None or parts.port == 0
            or parts.path or parts.query or parts.fragment or "\\" in url):
        raise ValueError("Use a local Ollama address without credentials or a path.")
    return url


def valid_vector(vector, size=None) -> bool:
    return (isinstance(vector, list) and 0 < len(vector) <= 65536 and (size is None or len(vector) == size)
            and all(type(v) in (float, int) and -1e30 < v < 1e30 and math.isfinite(v) for v in vector)
            and any(vector))


def vector_collection(embedder, key, suffix, size):
    base = f"{key}_{suffix}"
    if not getattr(embedder, "partition", False):
        return base
    return f"{base}_{embedder.key}_{size}"


def target_collections(key, names):
    pattern = re.compile(re.escape(key) + r"_(?:states|bugs)(?:_[0-9a-f]{16}_[0-9]+)?")
    return {name for name in names if pattern.fullmatch(name)}


class EmbeddingGenerator:
    """No implicit provider changes. Disable a failed model for this store's lifetime."""

    def __init__(self, model_name: str = "all-MiniLM-L6-v2", backend: str = "sentence-transformers",
                 endpoint: str = DEFAULT_URL) -> None:
        if backend not in {"sentence-transformers", "ollama"} or not model_name.strip():
            raise ValueError("Choose an embedding service and enter its model name.")
        self.backend = backend
        self.endpoint = local_ollama_url(endpoint) if backend == "ollama" else ""
        self._model_name = model_name.strip()
        # Preserve existing indexes for the original 384-dimensional default.
        self.partition = (backend, self._model_name) != ("sentence-transformers", "all-MiniLM-L6-v2")
        self._model = None
        self._available: Optional[bool] = None
        self.dimensions = None
        identity = f"{backend}\n{self.endpoint}\n{self._model_name}".encode()
        self.key = hashlib.sha256(identity).hexdigest()[:16]

    def _load(self) -> bool:
        if self._available is not None:
            return self._available
        if self.backend == "ollama":
            return self.embed("Connection check") is not None
        try:
            from sentence_transformers import SentenceTransformer
            self._model = SentenceTransformer(self._model_name)
            self._available = True
        except Exception:
            self._available = False
        return self._available

    @property
    def available(self) -> bool:
        return self._load()

    def status_description(self) -> str:
        state = {None: "not checked", False: "unavailable", True: "loaded"}[self._available]
        size = f" · {self.dimensions} dimensions" if self.dimensions and self._available else ""
        return f"{self.backend} embeddings ({state}){size}"

    def embed(self, text: str) -> Optional[List[float]]:
        results = self.embed_batch([text])
        return results[0] if results else None

    def embed_batch(self, texts: List[str]) -> Optional[List[List[float]]]:
        if self._available is False or not texts:
            return None
        try:
            if self.backend == "ollama":
                with requests.Session() as session:
                    session.trust_env = False
                    response = session.post(self.endpoint + "/api/embed", timeout=12, allow_redirects=False,
                                            json={"model": self._model_name, "input": texts})
                    if response.status_code != 200:
                        raise ValueError("Embedding request failed")
                    vectors = response.json()["embeddings"]
            else:
                if not self._load():
                    return None
                vectors = [v.tolist() for v in self._model.encode(texts, show_progress_bar=False)]
            if not isinstance(vectors, list) or len(vectors) != len(texts):
                raise ValueError("Unexpected vector count")
            size = self.dimensions or len(vectors[0])
            if not all(valid_vector(v, size) for v in vectors):
                raise ValueError("Invalid embedding or change of dimensions")
            self.dimensions = size
            self._available = True
            return vectors
        except Exception:
            self._available = False
            return None

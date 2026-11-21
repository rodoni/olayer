"""Prepare a bounded, source-derived NOAA ETOPO bed/geoid pair for manual scenes.

Requires h5py, numpy and tifffile; install them outside the workspace if needed.
This does not reproduce or validate the NOAA WCS server's response semantics.
"""

from __future__ import annotations

import argparse
import hashlib
from pathlib import Path

PRODUCTS = {
    "bed": (
        "ETOPO_2022_v1_15s_N60W030_bed.nc",
        "6c475a04a0ec3a62d015359a1fac292262deb1e9d32e0290db4740ad434bd0b8",
        -99999.0,
    ),
    "geoid": (
        "ETOPO_2022_v1_15s_N60W030_geoid.nc",
        "97a27e6547f4a23105584ca4a9b5d2648e1fe8c2fd1fef326617dc2b392514d5",
        9.96921e36,
    ),
}
DERIVATIVE_SHA256 = {
    "bed": "557ee464e781d3e46ee30db6bfef6fd65cd50060cf86f0d383265c7401808ea6",
    "geoid": "e4f9a154efc3b8dddbe2c2e39a1f0400f73cb0b37101c5e0c31a16dbad4b36b5",
}
GEO_KEYS = (
    1, 1, 0, 5, 1024, 0, 1, 2, 1025, 0, 1, 1, 2048, 0, 1, 4326,
    2051, 0, 1, 8901, 2054, 0, 1, 9102,
)
STEP = 1.0 / 240.0


def fingerprint(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def extract(path: Path, expected_sha: str, fill: float) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    import h5py
    import numpy as np

    if fingerprint(path) != expected_sha:
        raise ValueError(f"unexpected NOAA product checksum: {path}")
    with h5py.File(path, "r") as source:
        z = source["z"]
        lat = source["lat"][:]
        lon = source["lon"][:]
        if z.shape != (3600, 3600) or z.dtype != np.dtype("float32"):
            raise ValueError("unexpected ETOPO coverage shape or sample type")
        if z.attrs.get("units") != b"meters" or z.attrs.get("vert_crs_epsg") != b"EPSG:3855":
            raise ValueError("ETOPO band is not EGM2008 metres")
        if np.float32(z.attrs["_FillValue"][0]) != np.float32(fill):
            raise ValueError("unexpected NOAA source missing-value marker")
        if not np.allclose(np.diff(lat), STEP, rtol=0, atol=1e-12) or not np.allclose(
            np.diff(lon), STEP, rtol=0, atol=1e-12
        ):
            raise ValueError("unexpected NOAA coordinate spacing")
        # Source latitude is south-to-north. TIFF rows must be north-to-south.
        cells = z[1199:1225, 1200:1224][::-1].copy()
    if cells.shape != (26, 24) or not np.all(np.isfinite(cells)) or np.any(cells == np.float32(fill)):
        raise ValueError("selected source cells are incomplete or malformed")
    west = lon[1200] - STEP / 2
    east = lon[1223] + STEP / 2
    north = lat[1224] + STEP / 2
    south = lat[1199] - STEP / 2
    if not np.allclose([west, south, east, north], [-25, 49.99583333333333, -24.9, 50.10416666666667], rtol=0, atol=1e-9):
        raise ValueError("derived sample corners differ from the inspected footprint")
    return cells, lat, lon


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source_dir", type=Path, help="directory containing both downloaded NOAA NetCDF files")
    parser.add_argument("output_dir", type=Path, help="existing destination for the two derived GeoTIFFs")
    args = parser.parse_args()
    if not args.output_dir.is_dir():
        parser.error("output_dir must exist")
    try:
        import h5py
        import numpy as np
        import tifffile
    except ImportError as error:
        parser.error(f"missing source-conversion dependency: {error.name}; see module docstring")
    if tifffile.__version__ != "2026.11.16":
        parser.error("the pinned NOAA derivative requires tifffile 2026.11.16")

    source_coords = None
    for kind, (name, source_sha, fill) in PRODUCTS.items():
        path = args.source_dir / name
        cells, lat, lon = extract(path, source_sha, fill)
        if source_coords is not None and (not np.array_equal(lat, source_coords[0]) or not np.array_equal(lon, source_coords[1])):
            raise ValueError("NOAA bed and geoid coordinates do not coincide")
        source_coords = (lat, lon)
        nodata = format(float(np.float32(fill)), ".9g")
        output = args.output_dir / f"etopo-N60W030-{kind}-source-derived.tif"
        tifffile.imwrite(
            output,
            cells,
            byteorder=">",
            photometric="minisblack",
            planarconfig="contig",
            compression=None,
            rowsperstrip=1,
            metadata=None,
            description=f"NOAA ETOPO2022 {kind}; original NetCDF sha256={source_sha}; source-derived, not WCS response",
            extratags=[
                (33550, "d", 3, (STEP, STEP, 0.0), False),
                (33922, "d", 6, (0.0, 0.0, 0.0, -25.0, 50.10416666666667, 0.0), False),
                (34735, "H", len(GEO_KEYS), GEO_KEYS, False),
                (42113, "s", len(nodata), nodata, False),
            ],
        )
        derivative_sha = fingerprint(output)
        if derivative_sha != DERIVATIVE_SHA256[kind]:
            raise ValueError(f"unexpected derived TIFF layout for {kind}; review before native acceptance")
        print(f"{kind}: {output} sha256={derivative_sha} center={float(cells[13, 12])} nodata={nodata}")


if __name__ == "__main__":
    main()

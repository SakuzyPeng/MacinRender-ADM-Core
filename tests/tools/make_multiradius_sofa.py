#!/usr/bin/env python3
"""Repackage the two project-owned distance fixtures for the native ROOM tests."""
from pathlib import Path

import h5py
import numpy as np


def main():
    root = Path(__file__).resolve().parents[1] / "fixtures/sofa/distance"
    with (h5py.File(root / "near.sofa") as near, h5py.File(root / "far.sofa") as far,
          h5py.File(root / "multi.sofa", "w", libver="v108", track_order=True) as out):
        for name in ("Conventions", "Version", "SOFAConventions", "SOFAConventionsVersion",
                     "DataType", "RoomType"):
            out.attrs[name] = far.attrs[name]
        out.attrs["MRADMDistanceRadiiMetres"] = np.bytes_("[0.2, 1.5]")
        out.attrs["MRADMMeasurementsPerDistance"] = np.bytes_("6")
        out.attrs["MRADMReferenceRadiusMetres"] = np.bytes_("1.5")
        for key, value in (("ListenerPosition", [0., 0., 0.]), ("ListenerView", [1., 0., 0.])):
            dataset = out.create_dataset(key, data=[value])
            dataset.attrs["Type"] = np.bytes_("cartesian")
            dataset.attrs["Units"] = np.bytes_("metre")

        # Interleave radii, reverse the near directions and store right ear first.
        for name in ("SourcePosition", "Data.IR", "ReceiverPosition", "Data.SamplingRate"):
            data = far[name][:]
            options = {}
            if name in ("SourcePosition", "Data.IR"):
                data = np.stack((data, near[name][:][::-1]), axis=1).reshape(12, *data.shape[1:])
            if name == "Data.IR":
                data = data[:, ::-1]
                # 96 small chunks force the same multi-level index as a large SOFA.
                options = dict(chunks=(1, 1, 4), shuffle=True, compression="gzip")
            if name == "ReceiverPosition":
                data = data[::-1]
            dataset = out.create_dataset(name, data=data, **options)
            for key in ("Units", "Type"):
                if key in far[name].attrs:
                    dataset.attrs[key] = far[name].attrs[key]
        out.create_dataset("Data.Delay", data=np.zeros((12, 2))).attrs["Units"] = np.bytes_("samples")
        out.create_dataset("MRADMPointOrigin", data=np.tile([0., 1.], 6))
        out.create_dataset("MRADMPointOriginHighBand", data=np.tile([1., 2.], 6))


if __name__ == "__main__":
    main()

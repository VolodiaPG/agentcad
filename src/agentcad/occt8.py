"""Lets this package run on the Python package of OpenCascade 8, which build123d 0.13 and 0.14 use.

The package is written for OpenCascade 7. Version 8 removed names such as ``TopTools_ListOfShape``, so importing this
module puts them back as soon as something imports ``OCP``. The native program (blood/) imports it before it starts a
script or the daemon. With OpenCascade 7, nothing changes.
"""
import importlib.machinery
import sys

COLLECTIONS = {
    "TColStd": {"Array1OfInteger": "Array1_int", "Array1OfReal": "Array1_float", "HArray1OfBoolean": "HArray1_bool",
                "HArray1OfReal": "HArray1_float", "SequenceOfAsciiString": "Sequence_TCollection_AsciiString",
                "IndexedDataMapOfStringString": "IndexedDataMap_TCollection_AsciiString_TCollection_AsciiString"},
    "TColgp": {"Array1OfPnt": "Array1_gp_Pnt", "Array1OfVec": "Array1_gp_Vec", "Array2OfPnt": "Array2_gp_Pnt",
               "HArray1OfPnt": "HArray1_gp_Pnt", "HArray1OfPnt2d": "HArray1_gp_Pnt2d", "HArray2OfPnt": "HArray2_gp_Pnt"},
    "TDF": {"LabelSequence": "Sequence_TDF_Label"},
    "TopTools": {"HSequenceOfShape": "HSequence_TopoDS_Shape", "ListOfShape": "List_TopoDS_Shape",
                 "IndexedDataMapOfShapeListOfShape": "IndexedDataMap_TopoDS_Shape_List_TopoDS_Shape_TopTools_ShapeMapHasher",
                 "IndexedMapOfShape": "IndexedMap_TopoDS_Shape_TopTools_ShapeMapHasher",
                 "MapOfShape": "Map_TopoDS_Shape_TopTools_ShapeMapHasher"},
}


def restore(ocp):
    if not hasattr(ocp, "collections"):
        return  # OpenCascade 7
    for package, names in COLLECTIONS.items():
        for old, new in names.items():
            setattr(getattr(ocp, package), f"{package}_{old}", getattr(ocp.collections, new))
    ocp.GCE2d.GCE2d_MakeSegment = ocp.GC.GC_MakeSegment2d
    ocp.LProp3d.LProp3d_CLProps = ocp.GeomLProp.GeomLProp_CLProps
    ocp.NCollection.NCollection_Utf8String = ocp.NCollection.NCollection_String
    for kind in ("Vertex", "Edge", "Wire", "Face", "Shell", "Solid"):
        setattr(ocp.TopoDS.TopoDS, f"{kind}_s", getattr(ocp.TopoDS.TopoDS, kind))
    box = ocp.Bnd.Bnd_Box
    limits = box.Get
    box.Get = lambda self: (lambda b: (b.Xmin, b.Ymin, b.Zmin, b.Xmax, b.Ymax, b.Zmax))(limits(self))
    # Version 8 prints a report about each STEP file that it writes, straight to standard output.
    ocp.Message.Message.DefaultMessenger_s().RemovePrinters(ocp.Message.Message_PrinterOStream.get_type_descriptor_s())


def name_version(geometry_manifest):
    """Give the version of OpenCascade 8 as the native program writes it, "8.0.1", whatever package holds it."""
    of_package = geometry_manifest._kernel_version

    def kernel_version():
        import OCP

        return ".".join(OCP.__version__.split(".")[:3]) if hasattr(OCP, "collections") else of_package()

    geometry_manifest._kernel_version = kernel_version


# The modules that change, and how. Each change happens right after the module's import.
CHANGES = {"OCP.OCP": restore, "agentcad.geometry_manifest": name_version}


class _Finder(importlib.machinery.PathFinder):
    @classmethod
    def find_spec(cls, name, path=None, target=None):
        spec = super().find_spec(name, path, target) if name in CHANGES else None
        if spec:
            run = spec.loader.exec_module
            spec.loader.exec_module = lambda module: (run(module), CHANGES[name](module))
        return spec


sys.meta_path.insert(0, _Finder)

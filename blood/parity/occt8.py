"""Lets `src/agentcad` and CadQuery, both written for OpenCascade 7, run on Python's OpenCascade 8 package.

The native program contains OpenCascade 8, and the comparison with Python is only exact when both sides use the same
version. OpenCascade 8 removed names such as `TopTools_ListOfShape`; this module puts them back when `OCP` is imported.
`reference.sh` copies it into the reference Python, which imports it at start.

It also makes Pillow place the letters of a label itself. If the machine has FriBidi, Pillow leaves that to HarfBuzz,
which moves some letters by a pixel. The native program always places them as Pillow does without FriBidi.

And it gives the version of the OpenCascade package as the native program does, "8.0.1", without the package's own numbers.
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
    for package, names in COLLECTIONS.items():
        for old, new in names.items(): setattr(getattr(ocp, package), f"{package}_{old}", getattr(ocp.collections, new))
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


def place_letters(font):
    font.HAVE_RAQM = False


def shorten_version(metadata):
    full = metadata.version
    metadata.version = lambda name: ".".join(full(name).split(".")[:3]) if name == "cadquery-ocp" else full(name)


CHANGES = {"OCP.OCP": restore, "PIL._imagingft": place_letters, "importlib.metadata": shorten_version}


class Finder(importlib.machinery.PathFinder):
    @classmethod
    def find_spec(cls, name, path=None, target=None):
        spec = super().find_spec(name, path, target) if name in CHANGES else None
        if spec:
            run = spec.loader.exec_module
            spec.loader.exec_module = lambda module: (run(module), CHANGES[name](module))
        return spec


sys.meta_path.insert(0, Finder)

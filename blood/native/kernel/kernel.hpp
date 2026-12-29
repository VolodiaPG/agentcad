// The geometry kernel's operations. Each takes a JSON request and returns a JSON answer.
//
// Keep decisions out of here: an operation asks OpenCascade and reports what it said, and Blood does the rest.
// Shapes stay on this side and are named by a number that `load` and other operations return.
#pragma once
#include <NCollection_IndexedDataMap.hxx>
#include <NCollection_IndexedMap.hxx>
#include <NCollection_List.hxx>
#include <TopTools_ShapeMapHasher.hxx>
#include <TopoDS_Shape.hxx>
#include "json.hpp"

// Different shapes, numbered from 1 in the order in which they were found.
using ShapeSet = NCollection_IndexedMap<TopoDS_Shape, TopTools_ShapeMapHasher>;
// The same, each with the shapes that it is a part of.
using ShapeUsers = NCollection_IndexedDataMap<TopoDS_Shape, NCollection_List<TopoDS_Shape>, TopTools_ShapeMapHasher>;

using Operation = Json (*)(const Json&);

// `static Register r("name", function);` at file scope adds an operation.
struct Register { Register(const char* name, Operation operation); };

int64_t keep(const TopoDS_Shape& shape);
// The shape that `request[key]` names.
const TopoDS_Shape& kept(const Json& request, const char* key = "shape");

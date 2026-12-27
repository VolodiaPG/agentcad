// The geometry kernel's operations. Each takes a JSON request and returns a JSON answer.
//
// Keep decisions out of here: an operation asks OpenCascade and reports what it said, and Rattle does the rest.
// Shapes stay on this side and are named by a number that `load` and other operations return.
#pragma once
#include <TopoDS_Shape.hxx>
#include "json.hpp"

using Operation = Json (*)(const Json&);

// `static Register r("name", function);` at file scope adds an operation.
struct Register { Register(const char* name, Operation operation); };

int64_t keep(const TopoDS_Shape& shape);
// The shape that `request[key]` names.
const TopoDS_Shape& kept(const Json& request, const char* key = "shape");

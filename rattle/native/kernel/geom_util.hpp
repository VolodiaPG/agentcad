// Helpers shared by the geom_ operations.
#pragma once
#include "kernel.hpp"
#include <BRepCheck_Analyzer.hxx>
#include <TopoDS_Edge.hxx>
#include <TopoDS_Face.hxx>
#include <TopoDS_Shell.hxx>
#include <TopoDS_Solid.hxx>
#include <TopoDS_Vertex.hxx>
#include <TopAbs_ShapeEnum.hxx>
#include <TopExp.hxx>
#include <TopTools_IndexedMapOfShape.hxx>
#include <gp_Dir.hxx>
#include <gp_Pnt.hxx>
#include <cstdio>
#include <iostream>
#include <unistd.h>

// OpenCascade prints some warnings straight to standard output, which holds only the JSON answer. While one of
// these is alive they go to standard error.
struct Quiet {
  int saved;
  Quiet() { std::cout.flush(); fflush(stdout); saved = dup(1); dup2(2, 1); }
  ~Quiet() { std::cout.flush(); fflush(stdout); dup2(saved, 1); close(saved); }
};

// OpenCascade's check of a whole shape, on all cores. The findings are the same as on one.
struct Checked : BRepCheck_Analyzer {
  explicit Checked(const TopoDS_Shape& shape) : BRepCheck_Analyzer(shape, true, true) {}
};

inline TopTools_IndexedMapOfShape indexed(const TopoDS_Shape& shape, TopAbs_ShapeEnum kind) {
  TopTools_IndexedMapOfShape map;
  TopExp::MapShapes(shape, kind, map);
  return map;
}
inline Json point(const gp_Pnt& p) { return Json::point(p.X(), p.Y(), p.Z()); }
inline Json point(const gp_Dir& d) { return Json::point(d.X(), d.Y(), d.Z()); }
// The first `limit` of `count`, where an absent limit means all.
inline int limited(const Json& q, int count) {
  const Json* limit = q.find("limit");
  return limit && limit->integer() < count ? int(limit->integer()) : count;
}

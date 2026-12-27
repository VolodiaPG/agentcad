// What `agentcad import` needs from OpenCascade beyond the geometry operations.
#include <BRep_Builder.hxx>
#include <TopoDS_Compound.hxx>

#include "kernel.hpp"

// {shape} -> {shape}: a compound with the shape as its only member, as import writes a loose shape.
static Json import_compound(const Json& q) {
  TopoDS_Compound compound;
  BRep_Builder builder;
  builder.MakeCompound(compound);
  builder.Add(compound, kept(q));
  return Json::object().set("shape", keep(compound));
}
static Register r1("import_compound", import_compound);

// A small JSON value for the kernel's requests and answers.
#pragma once
#include <charconv>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <stdexcept>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

struct Json {
  enum Kind { Null, Bool, Int, Float, Text, List, Object } kind = Null;
  bool flag = false;
  int64_t whole = 0;
  double real = 0;
  std::string text;
  std::vector<Json> items;
  std::vector<std::pair<std::string, Json>> fields;

  Json() = default;
  Json(bool v) : kind(Bool), flag(v) {}
  Json(int v) : kind(Int), whole(v) {}
  Json(int64_t v) : kind(Int), whole(v) {}
  Json(double v) : kind(Float), real(v) {}
  Json(const char* v) : kind(Text), text(v) {}
  Json(std::string v) : kind(Text), text(std::move(v)) {}
  static Json list() { Json j; j.kind = List; return j; }
  static Json object() { Json j; j.kind = Object; return j; }
  static Json point(double x, double y, double z) { Json j = list(); j.add(x); j.add(y); j.add(z); return j; }

  Json& add(Json v) { items.push_back(std::move(v)); return *this; }
  Json& set(const char* key, Json v) { fields.emplace_back(key, std::move(v)); return *this; }
  const Json* find(std::string_view key) const {
    for (auto& f : fields) if (f.first == key) return f.second.kind == Null ? nullptr : &f.second;
    return nullptr;
  }
  const Json& at(std::string_view key) const {
    if (auto* v = find(key)) return *v;
    throw std::runtime_error("the request has no " + std::string(key));
  }
  double number() const { if (kind == Int) return double(whole); if (kind == Float) return real; throw std::runtime_error("expected a number"); }
  int64_t integer() const { if (kind == Int) return whole; throw std::runtime_error("expected an integer"); }
  const std::string& string() const { if (kind == Text) return text; throw std::runtime_error("expected text"); }
  double number(std::string_view key, double otherwise) const { auto* v = find(key); return v ? v->number() : otherwise; }
  bool truth(std::string_view key, bool otherwise) const { auto* v = find(key); return v && v->kind == Bool ? v->flag : otherwise; }

  void write(std::string& out) const {
    char buffer[40];
    switch (kind) {
      case Null: out += "null"; break;
      case Bool: out += flag ? "true" : "false"; break;
      case Int: out += std::to_string(whole); break;
      case Float: {
        if (std::isnan(real)) { out += "NaN"; break; }
        if (std::isinf(real)) { out += real > 0 ? "Infinity" : "-Infinity"; break; }
        // 17 digits read back as the same value.
        snprintf(buffer, sizeof buffer, "%.17g", real);
        out += buffer;
        if (std::string_view(buffer).find_first_of(".e") == std::string_view::npos) out += ".0";
        break;
      }
      case Text: quote(text, out); break;
      case List: {
        out += '[';
        for (size_t i = 0; i < items.size(); i++) { if (i) out += ','; items[i].write(out); }
        out += ']';
        break;
      }
      case Object: {
        out += '{';
        for (size_t i = 0; i < fields.size(); i++) { if (i) out += ','; quote(fields[i].first, out); out += ':'; fields[i].second.write(out); }
        out += '}';
      }
    }
  }
  static void quote(const std::string& s, std::string& out) {
    out += '"';
    for (unsigned char c : s) {
      if (c == '"' || c == '\\') { out += '\\'; out += char(c); }
      else if (c < 32) { char b[8]; snprintf(b, sizeof b, "\\u%04x", c); out += b; }
      else out += char(c);
    }
    out += '"';
  }
  static Json parse(std::string_view s) { size_t at = 0; return value(s, at); }

 private:
  static void space(std::string_view s, size_t& at) { while (at < s.size() && (s[at] == ' ' || s[at] == '\n' || s[at] == '\t' || s[at] == '\r')) at++; }
  [[noreturn]] static void bad() { throw std::runtime_error("bad request"); }
  static void utf8(uint32_t c, std::string& out) {
    if (c < 0x80) out += char(c);
    else if (c < 0x800) { out += char(0xc0 | c >> 6); out += char(0x80 | (c & 63)); }
    else if (c < 0x10000) { out += char(0xe0 | c >> 12); out += char(0x80 | (c >> 6 & 63)); out += char(0x80 | (c & 63)); }
    else { out += char(0xf0 | c >> 18); out += char(0x80 | (c >> 12 & 63)); out += char(0x80 | (c >> 6 & 63)); out += char(0x80 | (c & 63)); }
  }
  static uint32_t hex(std::string_view s, size_t& at) {
    uint32_t v = 0;
    if (at + 4 > s.size() || std::from_chars(s.data() + at, s.data() + at + 4, v, 16).ptr != s.data() + at + 4) bad();
    at += 4;
    return v;
  }
  static std::string quoted(std::string_view s, size_t& at) {
    std::string out;
    for (at++;;) {
      if (at >= s.size()) bad();
      char c = s[at++];
      if (c == '"') return out;
      if (c != '\\') { out += c; continue; }
      if (at >= s.size()) bad();
      switch (c = s[at++]) {
        case 'n': out += '\n'; break; case 't': out += '\t'; break; case 'r': out += '\r'; break;
        case 'b': out += '\b'; break; case 'f': out += '\f'; break;
        case 'u': {
          uint32_t code = hex(s, at);
          if (code >= 0xd800 && code < 0xdc00 && s.substr(at, 2) == "\\u") { at += 2; code = 0x10000 + ((code - 0xd800) << 10) + (hex(s, at) - 0xdc00); }
          utf8(code, out);
          break;
        }
        default: out += c;
      }
    }
  }
  static Json value(std::string_view s, size_t& at) {
    space(s, at);
    if (at >= s.size()) bad();
    auto word = [&](std::string_view w, Json v) { if (s.substr(at, w.size()) != w) bad(); at += w.size(); return v; };
    switch (s[at]) {
      case 'n': return word("null", Json());
      case 't': return word("true", Json(true));
      case 'f': return word("false", Json(false));
      case '"': return Json(quoted(s, at));
      case '[': {
        Json j = list();
        at++; space(s, at);
        if (at < s.size() && s[at] == ']') { at++; return j; }
        for (;;) { j.add(value(s, at)); space(s, at); if (at >= s.size()) bad(); if (s[at] == ',') at++; else if (s[at] == ']') { at++; return j; } else bad(); }
      }
      case '{': {
        Json j = object();
        at++; space(s, at);
        if (at < s.size() && s[at] == '}') { at++; return j; }
        for (;;) {
          space(s, at);
          if (at >= s.size() || s[at] != '"') bad();
          std::string key = quoted(s, at);
          space(s, at);
          if (at >= s.size() || s[at++] != ':') bad();
          j.fields.emplace_back(std::move(key), value(s, at));
          space(s, at);
          if (at >= s.size()) bad();
          if (s[at] == ',') at++; else if (s[at] == '}') { at++; return j; } else bad();
        }
      }
      default: {
        size_t end = at;
        while (end < s.size() && std::string_view("+-.eE0123456789").find(s[end]) != std::string_view::npos) end++;
        std::string number(s.substr(at, end - at));
        if (number.empty()) bad();
        at = end;
        if (number.find_first_of(".eE") == std::string::npos) return Json(int64_t(strtoll(number.c_str(), nullptr, 10)));
        return Json(strtod(number.c_str(), nullptr));
      }
    }
  }
};

// Read-only reflection of Tint's resolved source AST. Device-independent and
// separate from the command path. The authoring client applies its own rules,
// costs and diagnostics to the declarations, expressions and statements.
#if defined(_WIN32)
#define PE_WGPU_EXPORT
#else
#define PE_WGPU_EXPORT __attribute__((visibility("default")))
#endif

#include <algorithm>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

#include "src/tint/api/tint.h"
#include "src/tint/lang/core/constant/value.h"
#include "src/tint/lang/core/ir/module.h"
#include "src/tint/lang/core/ir/transform/substitute_overrides.h"
#include "src/tint/lang/core/type/abstract_int.h"
#include "src/tint/lang/core/type/array.h"
#include "src/tint/lang/core/type/matrix.h"
#include "src/tint/lang/core/type/pointer.h"
#include "src/tint/lang/core/type/reference.h"
#include "src/tint/lang/core/type/struct.h"
#include "src/tint/lang/core/type/swizzle_view.h"
#include "src/tint/lang/core/type/vector.h"
#include "src/tint/lang/core/type/void.h"
#include "src/tint/lang/wgsl/ast/assignment_statement.h"
#include "src/tint/lang/wgsl/ast/binary_expression.h"
#include "src/tint/lang/wgsl/ast/block_statement.h"
#include "src/tint/lang/wgsl/ast/break_if_statement.h"
#include "src/tint/lang/wgsl/ast/break_statement.h"
#include "src/tint/lang/wgsl/ast/call_expression.h"
#include "src/tint/lang/wgsl/ast/call_statement.h"
#include "src/tint/lang/wgsl/ast/case_selector.h"
#include "src/tint/lang/wgsl/ast/case_statement.h"
#include "src/tint/lang/wgsl/ast/compound_assignment_statement.h"
#include "src/tint/lang/wgsl/ast/const.h"
#include "src/tint/lang/wgsl/ast/const_assert.h"
#include "src/tint/lang/wgsl/ast/continue_statement.h"
#include "src/tint/lang/wgsl/ast/discard_statement.h"
#include "src/tint/lang/wgsl/ast/for_loop_statement.h"
#include "src/tint/lang/wgsl/ast/function.h"
#include "src/tint/lang/wgsl/ast/identifier.h"
#include "src/tint/lang/wgsl/ast/identifier_expression.h"
#include "src/tint/lang/wgsl/ast/if_statement.h"
#include "src/tint/lang/wgsl/ast/increment_decrement_statement.h"
#include "src/tint/lang/wgsl/ast/index_accessor_expression.h"
#include "src/tint/lang/wgsl/ast/let.h"
#include "src/tint/lang/wgsl/ast/literal_expression.h"
#include "src/tint/lang/wgsl/ast/loop_statement.h"
#include "src/tint/lang/wgsl/ast/member_accessor_expression.h"
#include "src/tint/lang/wgsl/ast/override.h"
#include "src/tint/lang/wgsl/ast/parameter.h"
#include "src/tint/lang/wgsl/ast/phony_expression.h"
#include "src/tint/lang/wgsl/ast/return_statement.h"
#include "src/tint/lang/wgsl/ast/struct.h"
#include "src/tint/lang/wgsl/ast/switch_statement.h"
#include "src/tint/lang/wgsl/ast/unary_op_expression.h"
#include "src/tint/lang/wgsl/ast/var.h"
#include "src/tint/lang/wgsl/ast/variable_decl_statement.h"
#include "src/tint/lang/wgsl/ast/while_statement.h"
#include "src/tint/lang/wgsl/program/program.h"
#include "src/tint/lang/wgsl/reader/parser/lexer.h"
#include "src/tint/lang/wgsl/reader/reader.h"
#include "src/tint/lang/wgsl/sem/builtin_fn.h"
#include "src/tint/lang/wgsl/sem/call.h"
#include "src/tint/lang/wgsl/sem/function.h"
#include "src/tint/lang/wgsl/sem/member_accessor_expression.h"
#include "src/tint/lang/wgsl/sem/module.h"
#include "src/tint/lang/wgsl/sem/value_constructor.h"
#include "src/tint/lang/wgsl/sem/value_conversion.h"
#include "src/tint/lang/wgsl/sem/variable.h"

namespace {
namespace ast = tint::ast;
namespace sem = tint::sem;
namespace types = tint::core::type;
using Type = types::Type;
using Text = std::string_view;

class Reflection {
    const tint::Program &program;
    const tint::Source::File &file;
    using Token = tint::wgsl::reader::Token;
    std::vector<Token> tokens;
    std::string out;
    std::vector<const Type *> types;
    std::unordered_map<const Type *, size_t> indices;

    void comma() {
        if (out.back() != '{' && out.back() != '[')
            out += ',';
    }
    void key(Text name) {
        comma();
        out += '"';
        out += name;
        out += "\":";
    }
    // All reflected strings come from resolved names or grammar tokens.
    void text(Text key_name, Text value) {
        key(key_name);
        out += '"';
        for (char c : value) {
            if (c == '\\' || c == '"')
                out += '\\';
            out += c;
        }
        out += '"';
    }
    void number(Text name, int64_t value) {
        key(name);
        out += std::to_string(value);
    }
    void kind(Text value) { text("kind", value); }
    size_t offset(tint::Source::Location loc) const {
        if (!loc.line || !loc.column || loc.line > file.content.line_ranges.size())
            return 0;
        return file.content.line_ranges[loc.line - 1].start + loc.column - 1;
    }
    void range(const ast::Node *node) {
        number("start", static_cast<int64_t>(offset(node->source.range.begin)));
        number("end", static_cast<int64_t>(offset(node->source.range.end)));
    }
    // Tint gives assignments the range of the operator. Expand it to the
    // complete write using Tint's tokens so comments and UTF-8 preserve
    // their exact original offsets, including inside a for header.
    void write_range(const ast::Statement *s) {
        if (tokens.empty())
            tokens = tint::wgsl::reader::Lexer(&file).Lex();
        auto op = offset(s->source.range.begin);
        auto it = std::lower_bound(tokens.begin(), tokens.end(), op, [&](const Token &t, size_t b) {
            return offset(t.source().range.begin) < b;
        });
        if (it == tokens.end()) {
            range(s);
            return;
        }
        auto edge = [&](int step) {
            using T = Token::Type;
            auto result = it->source().range;
            size_t depth = 0;
            for (auto i = it - tokens.begin() + step; i >= 0 && size_t(i) < tokens.size(); i += step) {
                const auto &t = tokens[size_t(i)];
                if (t.IsPlaceholder())
                    continue;
                if (t.Is(T::kSemicolon) || t.Is(T::kBraceLeft) || t.Is(T::kBraceRight))
                    break;
                if (t.Is(step > 0 ? T::kParenLeft : T::kParenRight))
                    ++depth;
                if (t.Is(step > 0 ? T::kParenRight : T::kParenLeft)) {
                    if (!depth)
                        break;
                    --depth;
                }
                result = t.source().range;
            }
            return offset(step > 0 ? result.end : result.begin);
        };
        number("start", static_cast<int64_t>(edge(-1)));
        number("end", static_cast<int64_t>(edge(1)));
    }
    void constant(const tint::core::constant::Value *value) {
        if (!value)
            return;
        number("constant", 1);
        if (value->Type()->IsIntegerScalar() || value->Type()->Is<types::AbstractInt>()) {
            number("integer", value->ValueAs<int64_t>());
        }
    }
    void type(Text name, const Type *t) {
        if (!t)
            return;
        t = t->UnwrapRef();
        if (auto *s = t->As<types::SwizzleView>())
            t = s->StoreType();
        auto [it, fresh] = indices.emplace(t, types.size());
        if (fresh)
            types.push_back(t);
        number(name, static_cast<int64_t>(it->second));
    }
    void describe(const Type *t) {
        out += '{';
        const auto name = t->FriendlyName();
        text("name", name);
        if (auto *a = t->As<types::Array>()) {
            kind("array");
            type("element", a->ElemType());
            if (auto n = a->ConstantCount())
                number("count", static_cast<int64_t>(*n));
        } else if (auto *v = t->As<types::Vector>()) {
            kind("vector");
            type("element", v->Type());
            number("width", static_cast<int64_t>(v->Width()));
        } else if (auto *m = t->As<types::Matrix>()) {
            kind("matrix");
            type("element", m->Type());
            number("width", static_cast<int64_t>(m->Columns()));
            number("rows", static_cast<int64_t>(m->Rows()));
        } else if (auto *s = t->As<types::Struct>()) {
            kind("struct");
            key("members");
            out += '[';
            for (auto *member : s->Members()) {
                comma();
                out += '{';
                text("name", member->Name().NameView());
                type("type", member->Type());
                out += '}';
            }
            out += ']';
        } else if (auto *p = t->As<types::Pointer>()) {
            kind("pointer");
            type("element", p->StoreType());
        } else {
            kind(t->IsScalar() ? Text(name) : Text("other"));
        }
        out += '}';
    }
    void variable(const ast::Variable *v) {
        out += '{';
        number("id", static_cast<int64_t>(v->node_id.value));
        kind(v->Is<ast::Parameter>() ? "param" : v->Kind());
        text("name", v->name->symbol.NameView());
        type("type", program.TypeOf(v));
        if (auto *sem = program.Sem().Get(v))
            constant(sem->ConstantValue());
        expr("init", v->initializer);
        out += '}';
    }
    static Text unary(tint::core::UnaryOp op) {
        using U = tint::core::UnaryOp;
        switch (op) {
        case U::kAddressOf:
            return "&";
        case U::kComplement:
            return "~";
        case U::kIndirection:
            return "*";
        case U::kNegation:
            return "-";
        case U::kNot:
            return "!";
        }
        return "";
    }
    void expr(Text name, const ast::Expression *e) {
        if (!e)
            return;
        key(name);
        expression(e);
    }
    void expression(const ast::Expression *e) {
        out += '{';
        auto *semantic = program.Sem().GetVal(e);
        if (semantic) {
            // A void call is a statement. Reflect the call and its operands
            // for the audit, but it introduces no value in the type arena.
            if (!semantic->Type()->Is<types::Void>())
                type("type", semantic->Type());
            constant(semantic->ConstantValue());
            // Both forms share the AST node. Reflect the implicit load before
            // unwrapping the variable, call or accessor it belongs to.
            const auto *value = semantic->UnwrapMaterialize();
            if (value->Type()->Is<types::Reference>())
                number("reference", 1);
            if (value->UnwrapLoad() != value)
                number("load", 1);
            semantic = semantic->Unwrap();
        }
        if (auto *id = e->As<ast::IdentifierExpression>()) {
            kind("identifier");
            text("name", id->identifier->symbol.NameView());
            if (auto *user = tint::As<sem::VariableUser>(semantic)) {
                number("id", static_cast<int64_t>(user->Variable()->Declaration()->node_id.value));
            }
        } else if (auto *b = e->As<ast::BinaryExpression>()) {
            kind("binary");
            text("op", ast::Operator(b->op));
            expr("left", b->lhs);
            expr("right", b->rhs);
        } else if (auto *u = e->As<ast::UnaryOpExpression>()) {
            kind("unary");
            text("op", unary(u->op));
            expr("expr", u->expr);
        } else if (auto *c = e->As<ast::CallExpression>()) {
            kind("call");
            text("name", c->target->identifier->symbol.NameView());
            if (auto *call = tint::As<sem::Call>(semantic)) {
                auto *target = call->Target();
                text("target", target->Is<sem::Function>()          ? "user"
                               : target->Is<sem::ValueConstructor>() ? "constructor"
                               : target->Is<sem::ValueConversion>()  ? "conversion"
                                                                     : "builtin");
            }
            key("args");
            out += '[';
            for (auto *arg : c->args) {
                comma();
                expression(arg);
            }
            out += ']';
        } else if (auto *i = e->As<ast::IndexAccessorExpression>()) {
            kind("index");
            expr("base", i->object);
            expr("index", i->index);
        } else if (auto *m = e->As<ast::MemberAccessorExpression>()) {
            kind(tint::Is<sem::Swizzle>(semantic) ? "swizzle" : "member");
            text("name", m->member->symbol.NameView());
            expr("base", m->object);
        } else if (e->Is<ast::PhonyExpression>()) {
            kind("phony");
        } else if (e->Is<ast::LiteralExpression>()) {
            kind("literal");
        } else {
            throw "unrecognized Tint expression";
        }
        out += '}';
    }
    void block(Text name, const ast::Statement *s) {
        if (!s)
            return;
        key(name);
        out += '[';
        if (auto *b = s->As<ast::BlockStatement>()) {
            for (auto *child : b->statements) {
                comma();
                statement(child);
            }
        } else {
            statement(s);
        }
        out += ']';
    }
    void statement(const ast::Statement *s) {
        out += '{';
        if (s->Is<ast::AssignmentStatement>() || s->Is<ast::CompoundAssignmentStatement>() ||
            s->Is<ast::IncrementDecrementStatement>()) {
            write_range(s);
        } else {
            range(s);
        }
        if (auto *d = s->As<ast::VariableDeclStatement>()) {
            kind("decl");
            key("var");
            variable(d->variable);
        } else if (auto *asgn = s->As<ast::AssignmentStatement>()) {
            kind("assign");
            text("op", "=");
            expr("left", asgn->lhs);
            expr("right", asgn->rhs);
        } else if (auto *casgn = s->As<ast::CompoundAssignmentStatement>()) {
            kind("assign");
            text("op", std::string(ast::Operator(casgn->op)) + "=");
            expr("left", casgn->lhs);
            expr("right", casgn->rhs);
        } else if (auto *inc = s->As<ast::IncrementDecrementStatement>()) {
            kind("increment");
            text("op", inc->increment ? "++" : "--");
            expr("left", inc->lhs);
        } else if (auto *call = s->As<ast::CallStatement>()) {
            kind("call");
            expr("expr", call->expr);
        } else if (auto *r = s->As<ast::ReturnStatement>()) {
            kind("return");
            expr("expr", r->value);
        } else if (auto *ifs = s->As<ast::IfStatement>()) {
            kind("if");
            expr("cond", ifs->condition);
            block("body", ifs->body);
            block("else", ifs->else_statement);
        } else if (auto *f = s->As<ast::ForLoopStatement>()) {
            kind("for");
            if (f->initializer) {
                key("init");
                statement(f->initializer);
            }
            expr("cond", f->condition);
            block("body", f->body);
            block("continuing", f->continuing);
        } else if (auto *w = s->As<ast::WhileStatement>()) {
            kind("while");
            expr("cond", w->condition);
            block("body", w->body);
        } else if (auto *l = s->As<ast::LoopStatement>()) {
            kind("loop");
            block("body", l->body);
            block("continuing", l->continuing);
        } else if (auto *blk = s->As<ast::BlockStatement>()) {
            kind("block");
            block("body", blk);
        } else if (auto *sw = s->As<ast::SwitchStatement>()) {
            kind("switch");
            expr("cond", sw->condition);
            key("cases");
            out += '[';
            for (auto *cs : sw->body) {
                comma();
                out += '{';
                key("selectors");
                out += '[';
                for (auto *sel : cs->selectors) {
                    comma();
                    if (sel->IsDefault())
                        out += "null";
                    else
                        expression(sel->expr);
                }
                out += ']';
                block("body", cs->body);
                out += '}';
            }
            out += ']';
        } else if (auto *bif = s->As<ast::BreakIfStatement>()) {
            kind("break_if");
            expr("cond", bif->condition);
        } else if (auto *ca = s->As<ast::ConstAssert>()) {
            kind("assert");
            expr("expr", ca->condition);
        } else if (s->Is<ast::BreakStatement>()) {
            kind("break");
        } else if (s->Is<ast::ContinueStatement>()) {
            kind("continue");
        } else if (s->Is<ast::DiscardStatement>()) {
            kind("discard");
        } else {
            throw "unrecognized Tint statement";
        }
        out += '}';
    }
    void function(const ast::Function *f) {
        out += '{';
        range(f);
        text("name", f->name->symbol.NameView());
        text("stage", f->IsEntryPoint() ? ast::ToString(f->PipelineStage()) : "none");
        key("params");
        out += '[';
        for (auto *p : f->params) {
            comma();
            variable(p);
        }
        out += ']';
        block("body", f->body);
        out += '}';
    }
    template <typename T> void globals(Text name) {
        key(name);
        out += '[';
        for (auto *node : program.Sem().Module()->DependencyOrderedDeclarations()) {
            if (auto *v = node->As<T>()) {
                comma();
                variable(v);
            }
        }
        out += ']';
    }

  public:
    Reflection(const tint::Program &p, const tint::Source::File &f) : program(p), file(f) {}

    std::string serialize() {
        out += '{';
        kind("tint");
        globals<ast::Override>("overrides");
        globals<ast::Const>("constants");
        globals<ast::Var>("global_variables");
        key("functions");
        out += '[';
        for (auto *node : program.Sem().Module()->DependencyOrderedDeclarations()) {
            if (auto *f = node->As<ast::Function>()) {
                comma();
                function(f);
            } else if (auto *s = node->As<ast::Struct>()) {
                auto *t = program.TypeOf(s);
                if (indices.emplace(t, types.size()).second)
                    types.push_back(t);
            }
        }
        out += ']';
        key("types");
        out += '[';
        // Describing one type may intern the type of a member.
        for (size_t i = 0; i < types.size(); ++i) {
            comma();
            describe(types[i]);
        }
        out += "]}";
        return std::move(out);
    }
};

struct TintLifetime {
    TintLifetime() { tint::Initialize(); }
    ~TintLifetime() { tint::Shutdown(); }
};

std::string reflect(Text source, uint32_t &status) {
    static TintLifetime initialized;
    tint::Source::File file("wgsl", source);
    auto program = tint::wgsl::reader::Parse(&file);
    if (!program.IsValid()) {
        status = 1;
        return program.Diagnostics().Str();
    }
    // Specialize a separate module, retaining unpruned AST and source ranges.
    auto ir = tint::wgsl::reader::ProgramToLoweredIR(program);
    if (ir != tint::Success) {
        status = 2;
        return ir.Failure().reason;
    }
    auto result = tint::core::ir::transform::SubstituteOverrides(ir.Get(), {});
    if (result != tint::Success) {
        status = 3;
        return result.Failure().reason;
    }
    return Reflection(program, file).serialize();
}
} // namespace

// Return the required output size even when the caller supplies a short buffer.
// A nonzero status means the returned UTF-8 string is a diagnostic.
extern "C" PE_WGPU_EXPORT uint64_t pe_wgpu_specialize_wgsl(const uint8_t *src, size_t bytes, uint8_t *out,
                                                           size_t capacity, uint32_t *status) {
    *status = 0;
    std::string data;
    try {
        data = reflect(Text(reinterpret_cast<const char *>(src), bytes), *status);
    } catch (const char *message) {
        *status = 5;
        data = message;
    } catch (...) {
        *status = 5;
        data = "could not serialize Tint program";
    }
    if (capacity && !data.empty())
        std::memcpy(out, data.data(), std::min(capacity, data.size()));
    return data.size();
}

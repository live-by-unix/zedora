/* Zedora runtime implementation. See zrt.h for the value model. */
#include "zrt.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>

static int64_t to_i64(ZVal v);

static void oom(void) {
    fprintf(stderr, "zrt: out of memory\n");
    exit(1);
}

void *zrt_alloc(size_t n) {
    void *p = malloc(n ? n : 1);
    if (!p) oom();
    return p;
}

void *zrt_realloc(void *p, size_t n) {
    void *q = realloc(p, n ? n : 1);
    if (!q) oom();
    return q;
}

void zrt_panic(const char *msg) {
    fprintf(stderr, "panic: %s\n", msg ? msg : "unknown error");
    exit(134);
}

void zrt_panic_val(ZVal v) {
    ZVal s = zrt_str_from_val(v);
    ZStr *zs = (ZStr *)(intptr_t)s.payload;
    fprintf(stderr, "panic: %.*s\n", (int)zs->len, zs->data);
    exit(134);
}

/* ---------- constructors ---------- */

ZVal zrt_void(void)    { ZVal v = { ZV_VOID, 0, 0 }; return v; }
ZVal zrt_bool(int64_t x){ ZVal v = { ZV_BOOL, 0, x ? 1 : 0 }; return v; }
ZVal zrt_char(int64_t x){ ZVal v = { ZV_CHAR, 0, x }; return v; }
ZVal zrt_int(int64_t x) { ZVal v = { ZV_INT, 0, x }; return v; }
ZVal zrt_null(void)    { ZVal v = { ZV_NULL, 0, 0 }; return v; }

ZVal zrt_float(double x) {
    ZVal v;
    float f = (float)x;
    uint32_t bits;
    memcpy(&bits, &f, 4);
    v.tag = ZV_FLOAT; v._pad = 0; v.payload = (int64_t)(uint64_t)bits; return v;
}
ZVal zrt_double(double x) {
    ZVal v;
    uint64_t bits;
    memcpy(&bits, &x, 8);
    v.tag = ZV_DOUBLE; v._pad = 0; v.payload = (int64_t)bits; return v;
}

ZVal zrt_str_new_len(const char *s, int64_t len) {
    ZStr *zs = (ZStr *)zrt_alloc(sizeof(ZStr));
    zs->len = len;
    zs->cap = len + 1;
    zs->data = (char *)zrt_alloc((size_t)len + 1);
    if (len > 0 && s) memcpy(zs->data, s, (size_t)len);
    zs->data[len] = 0;
    ZVal v = { ZV_STR, 0, (int64_t)(intptr_t)zs };
    return v;
}

ZVal zrt_str_new(const char *s) {
    return zrt_str_new_len(s, s ? (int64_t)strlen(s) : 0);
}

ZVal zrt_array_new(void) {
    ZArr *a = (ZArr *)zrt_alloc(sizeof(ZArr));
    a->len = 0; a->cap = 0; a->data = NULL;
    ZVal v = { ZV_ARRAY, 0, (int64_t)(intptr_t)a };
    return v;
}

ZVal zrt_array_with_cap(int64_t cap) {
    ZArr *a = (ZArr *)zrt_alloc(sizeof(ZArr));
    a->len = 0; a->cap = cap;
    a->data = cap > 0 ? (ZVal *)zrt_alloc(sizeof(ZVal) * (size_t)cap) : NULL;
    ZVal v = { ZV_ARRAY, 0, (int64_t)(intptr_t)a };
    return v;
}

ZVal zrt_struct_new(int64_t type_id, int64_t nfields) {
    ZStruct *s = (ZStruct *)zrt_alloc(sizeof(ZStruct));
    s->type_id = type_id;
    s->nfields = nfields;
    s->fields = nfields > 0 ? (ZVal *)zrt_alloc(sizeof(ZVal) * (size_t)nfields) : NULL;
    for (int64_t i = 0; i < nfields; i++) s->fields[i] = zrt_void();
    ZVal v = { ZV_STRUCT, 0, (int64_t)(intptr_t)s };
    return v;
}

ZVal zrt_enum_new(int64_t enum_id, int64_t variant, int64_t npayload) {
    ZEnum *e = (ZEnum *)zrt_alloc(sizeof(ZEnum));
    e->enum_id = enum_id;
    e->variant = variant;
    e->npayload = npayload;
    e->payload = npayload > 0 ? (ZVal *)zrt_alloc(sizeof(ZVal) * (size_t)npayload) : NULL;
    for (int64_t i = 0; i < npayload; i++) e->payload[i] = zrt_void();
    ZVal v = { ZV_ENUM, 0, (int64_t)(intptr_t)e };
    return v;
}

ZVal zrt_tuple_new(int64_t n) {
    ZTuple *t = (ZTuple *)zrt_alloc(sizeof(ZTuple));
    t->n = n;
    t->items = n > 0 ? (ZVal *)zrt_alloc(sizeof(ZVal) * (size_t)n) : NULL;
    for (int64_t i = 0; i < n; i++) t->items[i] = zrt_void();
    ZVal v = { ZV_TUPLE, 0, (int64_t)(intptr_t)t };
    return v;
}

ZVal zrt_range(int64_t start, int64_t end, int64_t inclusive) {
    /* materialize as array of ints */
    ZVal arr = zrt_array_new();
    ZArr *a = (ZArr *)(intptr_t)arr.payload;
    int64_t n = inclusive ? (end - start + 1) : (end - start);
    if (n < 0) n = 0;
    if (a->cap < n) {
        a->cap = n;
        a->data = (ZVal *)zrt_realloc(a->data, sizeof(ZVal) * (size_t)n);
    }
    for (int64_t i = 0; i < n; i++) a->data[a->len++] = zrt_int(start + i);
    return arr;
}

ZVal zrt_func_env(int64_t tramp_ptr, ZVal *env, int64_t nenv) {
    ZClosure *c = (ZClosure *)zrt_alloc(sizeof(ZClosure));
    c->tramp = tramp_ptr;
    c->nenv = nenv;
    c->env = NULL;
    if (nenv > 0 && env) {
        c->env = (ZVal *)zrt_alloc(sizeof(ZVal) * (size_t)nenv);
        memcpy(c->env, env, sizeof(ZVal) * (size_t)nenv);
    }
    ZVal v = { ZV_FUNC, 0, (int64_t)(intptr_t)c };
    return v;
}

ZVal zrt_func(int64_t tramp_ptr) {
    return zrt_func_env(tramp_ptr, NULL, 0);
}

/* Indirect call through a trampoline. The trampoline signature is
 * ZVal (*)(int64_t argc, ZVal *argv, ZVal *env): `env` is the closure's
 * persistent capture array (NULL for plain function values). */
ZVal zrt_invoke(ZVal fn, ZVal *argv, int64_t argc) {
    ZClosure *c = (ZClosure *)(intptr_t)fn.payload;
    if (c == NULL) {
        ZVal v = { ZV_VOID, 0, 0 };
        return v;
    }
    return ((ZVal (*)(int64_t, ZVal *, ZVal *))(intptr_t)c->tramp)(
        argc, argv, c->env);
}

/* ---------- string ops ---------- */

ZVal zrt_str_concat(ZVal a, ZVal b) {
    if (a.tag != ZV_STR) a = zrt_str_from_val(a);
    if (b.tag != ZV_STR) b = zrt_str_from_val(b);
    ZStr *x = (ZStr *)(intptr_t)a.payload;
    ZStr *y = (ZStr *)(intptr_t)b.payload;
    int64_t n = x->len + y->len;
    ZVal r = zrt_str_new_len(NULL, n);
    ZStr *z = (ZStr *)(intptr_t)r.payload;
    memcpy(z->data, x->data, (size_t)x->len);
    memcpy(z->data + x->len, y->data, (size_t)y->len);
    return r;
}

int64_t zrt_str_len(ZVal s) {
    if (s.tag != ZV_STR) { ZVal t = zrt_str_from_val(s); s = t; }
    return ((ZStr *)(intptr_t)s.payload)->len;
}

int64_t zrt_str_eq(ZVal a, ZVal b) {
    ZStr *x = (ZStr *)(intptr_t)a.payload;
    ZStr *y = (ZStr *)(intptr_t)b.payload;
    if (x->len != y->len) return 0;
    return memcmp(x->data, y->data, (size_t)x->len) == 0;
}

/* UTF-8 helpers: strings are indexed/sliced by codepoint (matching zvm),
 * storage stays UTF-8 bytes. */
static int utf8_seqlen(unsigned char c) {
    if (c < 0x80) return 1;
    if ((c & 0xE0) == 0xC0) return 2;
    if ((c & 0xF0) == 0xE0) return 3;
    return 4;
}

/* Byte offset of codepoint index `ci`, or len if ci >= count. */
static int64_t utf8_byte_off(const char *d, int64_t len, int64_t ci) {
    int64_t pos = 0, k = 0;
    while (k < ci && pos < len) {
        int w = utf8_seqlen((unsigned char)d[pos]);
        if (pos + w > len) w = 1;
        pos += w;
        k++;
    }
    return pos;
}

static int64_t utf8_count(const char *d, int64_t len) {
    int64_t n = 0;
    for (int64_t i = 0; i < len;) {
        int w = utf8_seqlen((unsigned char)d[i]);
        if (i + w > len) w = 1;
        i += w;
        n++;
    }
    return n;
}

/* Decode the codepoint starting at byte offset `i`. */
static uint32_t utf8_decode_at(const unsigned char *d, int64_t len, int64_t i) {
    uint32_t cp;
    int n;
    if (d[i] < 0x80) { cp = d[i]; n = 1; }
    else if ((d[i] & 0xE0) == 0xC0) { cp = d[i] & 0x1F; n = 2; }
    else if ((d[i] & 0xF0) == 0xE0) { cp = d[i] & 0x0F; n = 3; }
    else { cp = d[i] & 0x07; n = 4; }
    for (int k = 1; k < n && i + k < len; k++) cp = (cp << 6) | (d[i + k] & 0x3F);
    return cp;
}

ZVal zrt_str_char_at(ZVal s, int64_t i) {
    ZStr *z = (ZStr *)(intptr_t)s.payload;
    if (s.tag != ZV_STR) { ZVal t = zrt_str_from_val(s); s = t; z = (ZStr *)(intptr_t)s.payload; }
    int64_t n = utf8_count(z->data, z->len);
    if (i < 0 || i >= n) {
        fprintf(stderr, "panic: string index out of bounds (%lld)\n", (long long)i);
        exit(134);
    }
    int64_t off = utf8_byte_off(z->data, z->len, i);
    ZVal v = { ZV_CHAR, 0, (int64_t)utf8_decode_at((unsigned char *)z->data, z->len, off) };
    return v;
}

/* ---------- array ops ---------- */

int64_t zrt_arr_len(ZVal a) {
    switch (a.tag) {
        case ZV_ARRAY: return ((ZArr *)(intptr_t)a.payload)->len;
        case ZV_STR:   return ((ZStr *)(intptr_t)a.payload)->len;
        case ZV_TUPLE: return ((ZTuple *)(intptr_t)a.payload)->n;
        default: return 0;
    }
}

void zrt_arr_push(ZVal *a, ZVal v) {
    ZArr *arr = (ZArr *)(intptr_t)a->payload;
    if (arr->len >= arr->cap) {
        arr->cap = arr->cap ? arr->cap * 2 : 8;
        arr->data = (ZVal *)zrt_realloc(arr->data, sizeof(ZVal) * (size_t)arr->cap);
    }
    arr->data[arr->len++] = v;
}

/* ---------- slicing ---------- */

/* Normalize a slice bound: ZV_NULL/ZV_VOID → dflt, negatives count from
 * the end, result clamped to [0, len]. */
static int64_t zrt_bound(ZVal b, int64_t len, int64_t dflt) {
    if (b.tag == ZV_NULL || b.tag == ZV_VOID) return dflt;
    int64_t i = to_i64(b);
    if (i < 0) i += len;
    if (i < 0) i = 0;
    if (i > len) i = len;
    return i;
}

static void zrt_slice_span(int64_t len, ZVal lo, ZVal hi, int64_t hi_incl,
                           int64_t *a, int64_t *b) {
    int64_t x = zrt_bound(lo, len, 0);
    int64_t y = zrt_bound(hi, len, len);
    if (hi_incl && hi.tag != ZV_NULL && hi.tag != ZV_VOID && y < len) y += 1;
    if (y < x) y = x;
    *a = x;
    *b = y;
}

ZVal zrt_slice(ZVal v, ZVal lo, ZVal hi, int64_t hi_incl) {
    int64_t a, b;
    switch (v.tag) {
        case ZV_STR: {
            ZStr *s = (ZStr *)(intptr_t)v.payload;
            /* bounds are codepoint indices; map to byte offsets */
            int64_t n = utf8_count(s->data, s->len);
            zrt_slice_span(n, lo, hi, hi_incl, &a, &b);
            int64_t ba = utf8_byte_off(s->data, s->len, a);
            int64_t bb = utf8_byte_off(s->data, s->len, b);
            ZVal r = zrt_str_new_len(NULL, bb - ba);
            ZStr *z = (ZStr *)(intptr_t)r.payload;
            memcpy(z->data, s->data + ba, (size_t)(bb - ba));
            return r;
        }
        case ZV_ARRAY: {
            ZArr *arr = (ZArr *)(intptr_t)v.payload;
            zrt_slice_span(arr->len, lo, hi, hi_incl, &a, &b);
            ZVal r = zrt_array_with_cap(b - a);
            ZArr *o = (ZArr *)(intptr_t)r.payload;
            memcpy(o->data, arr->data + a, (size_t)(b - a) * sizeof(ZVal));
            o->len = b - a;
            return r;
        }
        case ZV_TUPLE: {
            ZTuple *t = (ZTuple *)(intptr_t)v.payload;
            zrt_slice_span(t->n, lo, hi, hi_incl, &a, &b);
            ZVal r = zrt_tuple_new(b - a);
            ZTuple *o = (ZTuple *)(intptr_t)r.payload;
            memcpy(o->items, t->items + a, (size_t)(b - a) * sizeof(ZVal));
            return r;
        }
        default:
            fprintf(stderr, "panic: cannot slice this value\n");
            exit(134);
    }
}

/* ---------- string repetition ---------- */

ZVal zrt_str_repeat(ZVal s, int64_t n) {
    if (s.tag != ZV_STR) s = zrt_str_from_val(s);
    ZStr *x = (ZStr *)(intptr_t)s.payload;
    if (n <= 0 || x->len == 0) return zrt_str_new_len("", 0);
    if (n > INT64_MAX / x->len) {
        fprintf(stderr, "panic: string repeat count too large\n");
        exit(134);
    }
    int64_t total = x->len * n;
    ZVal r = zrt_str_new_len(NULL, total);
    ZStr *z = (ZStr *)(intptr_t)r.payload;
    memcpy(z->data, x->data, (size_t)x->len);
    for (int64_t done = x->len; done < total; done += x->len) {
        int64_t chunk = total - done < x->len ? total - done : x->len;
        memcpy(z->data + done, z->data, (size_t)chunk);
    }
    return r;
}

/* ---------- Option / Result helpers ---------- */

/* e is an enum ZVal; returns bool zval: e.enum_id == eid && e.variant == var */
ZVal zrt_is_variant(ZVal e, int64_t eid, int64_t var) {
    int ok = 0;
    if (e.tag == ZV_ENUM) {
        ZEnum *en = (ZEnum *)(intptr_t)e.payload;
        ok = (en->enum_id == eid && en->variant == var);
    }
    ZVal v = { ZV_BOOL, 0, ok };
    return v;
}

/* unwrap: variant-0 payload of Option/Result; panics on None/Err. */
ZVal zrt_unwrap(ZVal e) {
    if (e.tag != ZV_ENUM) {
        fprintf(stderr, "panic: unwrap called on non-enum value\n");
        exit(134);
    }
    ZEnum *en = (ZEnum *)(intptr_t)e.payload;
    if (en->variant != 0 || en->npayload < 1) {
        fprintf(stderr, "panic: called unwrap on none/err value\n");
        exit(134);
    }
    return en->payload[0];
}

/* unwrap_or: variant-0 payload, else the default argument. */
ZVal zrt_unwrap_or(ZVal e, ZVal dflt) {
    if (e.tag == ZV_ENUM) {
        ZEnum *en = (ZEnum *)(intptr_t)e.payload;
        if (en->variant == 0 && en->npayload >= 1) return en->payload[0];
    }
    return dflt;
}

/* ---------- char methods ---------- */

static int zrt_cp_is(uint32_t cp, int kind) {
    int lower = (cp >= 'a' && cp <= 'z') || ((cp >= 0xE0 && cp <= 0xFE) && cp != 0xF7);
    int upper = (cp >= 'A' && cp <= 'Z') || ((cp >= 0xC0 && cp <= 0xDE) && cp != 0xD7);
    int alpha = lower || upper
        || (cp >= 0xAA && cp <= 0xB4) || (cp >= 0xB5 && cp <= 0xB6)
        || (cp >= 0xBA && cp <= 0xBF) || (cp >= 0xC0 && cp <= 0xD6)
        || (cp >= 0xD8 && cp <= 0xF6) || (cp >= 0xF8 && cp <= 0xFF)
        || cp >= 0x100;
    int digit = (cp >= '0' && cp <= '9') || (cp >= 0x660 && cp <= 0x669)
        || (cp >= 0x6F0 && cp <= 0x6F9);
    switch (kind) {
        case 0: return digit;
        case 1: return alpha;
        case 2: return alpha || digit;
        case 3: return cp == ' ' || cp == '\t' || cp == '\n' || cp == '\r'
            || cp == 0x0B || cp == 0x0C;
        case 4: return upper;
        default: return lower;
    }
}

ZVal zrt_char_upper(ZVal c) {
    int64_t cp = c.payload;
    if (cp >= 'a' && cp <= 'z') cp -= 32;
    else if (cp >= 0xE0 && cp <= 0xFE && cp != 0xF7) cp -= 32;
    return zrt_char(cp);
}

ZVal zrt_char_lower(ZVal c) {
    int64_t cp = c.payload;
    if (cp >= 'A' && cp <= 'Z') cp += 32;
    else if (cp >= 0xC0 && cp <= 0xDE && cp != 0xD7) cp += 32;
    return zrt_char(cp);
}

ZVal zrt_char_is(ZVal c, int64_t kind) {
    return zrt_bool(zrt_cp_is((uint32_t)c.payload, (int)kind));
}

ZVal zrt_index(ZVal c, ZVal i) {
    int64_t idx = i.payload;
    switch (c.tag) {
        case ZV_ARRAY: {
            ZArr *a = (ZArr *)(intptr_t)c.payload;
            if (idx < 0 || idx >= a->len) {
                fprintf(stderr, "panic: array index out of bounds (%lld)\n", (long long)idx);
                exit(134);
            }
            return a->data[idx];
        }
        case ZV_STR: {
            ZVal ch = zrt_str_char_at(c, idx);
            return ch;
        }
        case ZV_TUPLE: {
            ZTuple *t = (ZTuple *)(intptr_t)c.payload;
            if (idx < 0 || idx >= t->n) {
                fprintf(stderr, "panic: tuple index out of bounds\n");
                exit(134);
            }
            return t->items[idx];
        }
        default:
            fprintf(stderr, "panic: cannot index value of this type\n");
            exit(134);
    }
}

void zrt_index_set(ZVal c, ZVal i, ZVal v) {
    int64_t idx = i.payload;
    if (c.tag == ZV_ARRAY) {
        ZArr *a = (ZArr *)(intptr_t)c.payload;
        if (idx < 0 || idx >= a->len) {
            fprintf(stderr, "panic: array index out of bounds (%lld)\n", (long long)idx);
            exit(134);
        }
        a->data[idx] = v;
        return;
    }
    if (c.tag == ZV_TUPLE) {
        ZTuple *t = (ZTuple *)(intptr_t)c.payload;
        if (idx < 0 || idx >= t->n) {
            fprintf(stderr, "panic: tuple index out of bounds\n");
            exit(134);
        }
        t->items[idx] = v;
        return;
    }
    fprintf(stderr, "panic: cannot assign through index of this type\n");
    exit(134);
}

/* ---------- numeric helpers ---------- */

static int is_float_tag(int32_t t) { return t == ZV_FLOAT || t == ZV_DOUBLE; }
static int is_int_tag(int32_t t) {
    return (t >= ZV_INT && t <= ZV_U128) || t == ZV_BOOL || t == ZV_CHAR;
}

static double to_f64(ZVal v) {
    switch (v.tag) {
        case ZV_DOUBLE: { double d; memcpy(&d, &v.payload, 8); return d; }
        case ZV_FLOAT: { uint32_t b = (uint32_t)v.payload; float f; memcpy(&f, &b, 4); return (double)f; }
        case ZV_INT: case ZV_I8: case ZV_I16: case ZV_I32: case ZV_I64: case ZV_I128:
        case ZV_U8: case ZV_U16: case ZV_U32: case ZV_U64: case ZV_U128:
        case ZV_BOOL: case ZV_CHAR:
            return (double)v.payload;
        default: return 0.0;
    }
}

static int64_t to_i64(ZVal v) { return v.payload; }

static int result_is_float(ZVal a, ZVal b) {
    return is_float_tag(a.tag) || is_float_tag(b.tag);
}

static ZVal float_result(double d, int want_f32) {
    if (want_f32) return zrt_float(d);
    return zrt_double(d);
}

static int both_f32(ZVal a, ZVal b) {
    return a.tag == ZV_FLOAT && b.tag == ZV_FLOAT;
}

static ZVal zrt_arr_concat(ZVal a, ZVal b) {
    ZArr *x = (ZArr *)(intptr_t)a.payload;
    ZArr *y = (ZArr *)(intptr_t)b.payload;
    ZVal r = zrt_array_with_cap(x->len + y->len);
    ZArr *o = (ZArr *)(intptr_t)r.payload;
    memcpy(o->data, x->data, (size_t)x->len * sizeof(ZVal));
    memcpy(o->data + x->len, y->data, (size_t)y->len * sizeof(ZVal));
    o->len = x->len + y->len;
    return r;
}

/* `x as T` — numeric/bool/char/string conversions. */
ZVal zrt_cast(ZVal v, int64_t to_tag) {
    int32_t tt = (int32_t)to_tag;
    if (v.tag == tt) return v;
    switch (tt) {
        case ZV_BOOL: {
            int64_t b;
            if (is_float_tag(v.tag)) b = to_f64(v) != 0.0;
            else if (is_int_tag(v.tag)) b = v.payload != 0;
            else if (v.tag == ZV_STR) b = ((ZStr *)(intptr_t)v.payload)->len > 0;
            else b = 0;
            return zrt_bool(b);
        }
        case ZV_CHAR: {
            int64_t c;
            if (is_float_tag(v.tag)) c = (int64_t)to_f64(v);
            else if (is_int_tag(v.tag)) c = v.payload;
            else c = 0;
            return zrt_char(c & 0x10FFFF);
        }
        case ZV_FLOAT:  return zrt_float((float)to_f64(v));
        case ZV_DOUBLE: return zrt_double(to_f64(v));
        case ZV_STR:    return zrt_str_from_val(v);
        default: break;
    }
    /* int family targets */
    if (is_int_tag(tt)) {
        int64_t p;
        if (is_float_tag(v.tag)) p = (int64_t)to_f64(v);
        else if (is_int_tag(v.tag)) p = v.payload;
        else if (v.tag == ZV_STR) {
            ZStr *s = (ZStr *)(intptr_t)v.payload;
            char *tmp = (char *)zrt_alloc((size_t)s->len + 1);
            memcpy(tmp, s->data, (size_t)s->len); tmp[s->len] = 0;
            p = strtoll(tmp, NULL, 10);
        } else p = 0;
        switch (tt) {
            case ZV_I8:   p = (int64_t)(int8_t)p; break;
            case ZV_I16:  p = (int64_t)(int16_t)p; break;
            case ZV_I32:  p = (int64_t)(int32_t)p; break;
            case ZV_U8:   p = (int64_t)(uint8_t)p; break;
            case ZV_U16:  p = (int64_t)(uint16_t)p; break;
            case ZV_U32:  p = (int64_t)(uint32_t)p; break;
            default: break;
        }
        ZVal r = { (int32_t)tt, 0, p };
        return r;
    }
    return v;
}

ZVal zrt_add(ZVal a, ZVal b) {
    if (a.tag == ZV_STR || b.tag == ZV_STR) return zrt_str_concat(a, b);
    if (a.tag == ZV_ARRAY && b.tag == ZV_ARRAY) return zrt_arr_concat(a, b);
    if (result_is_float(a, b)) {
        return float_result(to_f64(a) + to_f64(b), both_f32(a, b) && a.tag != ZV_DOUBLE && b.tag != ZV_DOUBLE);
    }
    ZVal v = { ZV_INT, 0, (int64_t)((uint64_t)to_i64(a) + (uint64_t)to_i64(b)) };
    return v;
}

ZVal zrt_sub(ZVal a, ZVal b) {
    if (result_is_float(a, b)) return float_result(to_f64(a) - to_f64(b), both_f32(a, b));
    ZVal v = { ZV_INT, 0, (int64_t)((uint64_t)to_i64(a) - (uint64_t)to_i64(b)) };
    return v;
}

ZVal zrt_mul(ZVal a, ZVal b) {
    if (result_is_float(a, b)) return float_result(to_f64(a) * to_f64(b), both_f32(a, b));
    if (a.tag == ZV_STR || b.tag == ZV_STR) {
        ZVal s = a.tag == ZV_STR ? a : b;
        ZVal n = a.tag == ZV_STR ? b : a;
        return zrt_str_repeat(s, to_i64(n));
    }
    ZVal v = { ZV_INT, 0, (int64_t)((uint64_t)to_i64(a) * (uint64_t)to_i64(b)) };
    return v;
}

ZVal zrt_div(ZVal a, ZVal b) {
    if (result_is_float(a, b)) {
        double d = to_f64(b);
        if (d == 0.0) { fprintf(stderr, "panic: division by zero\n"); exit(134); }
        return float_result(to_f64(a) / d, both_f32(a, b));
    }
    int64_t d = to_i64(b);
    if (d == 0) { fprintf(stderr, "panic: division by zero\n"); exit(134); }
    ZVal v = { ZV_INT, 0, to_i64(a) / d };
    return v;
}

ZVal zrt_mod(ZVal a, ZVal b) {
    if (result_is_float(a, b)) {
        double d = to_f64(b);
        if (d == 0.0) { fprintf(stderr, "panic: division by zero\n"); exit(134); }
        return float_result(fmod(to_f64(a), d), both_f32(a, b));
    }
    int64_t d = to_i64(b);
    if (d == 0) { fprintf(stderr, "panic: division by zero\n"); exit(134); }
    ZVal v = { ZV_INT, 0, to_i64(a) % d };
    return v;
}

ZVal zrt_neg(ZVal a) {
    if (result_is_float(a, a)) return float_result(-to_f64(a), a.tag == ZV_FLOAT);
    ZVal v = { ZV_INT, 0, (int64_t)(0ULL - (uint64_t)to_i64(a)) };
    return v;
}

ZVal zrt_bnot(ZVal a) { ZVal v = { ZV_INT, 0, ~to_i64(a) }; return v; }
ZVal zrt_not(ZVal a)  { ZVal v = { ZV_BOOL, 0, !zrt_truthy(a) }; return v; }

static int cmp_vals(ZVal a, ZVal b) {
    if (a.tag == ZV_STR && b.tag == ZV_STR) return zrt_strcmp(a, b);
    if (result_is_float(a, b)) {
        double x = to_f64(a), y = to_f64(b);
        return (x > y) - (x < y);
    }
    int64_t x = to_i64(a), y = to_i64(b);
    return (x > y) - (x < y);
}

/* Structural equality with a depth cap so cyclic aggregates degrade to
 * reference equality instead of recursing forever. */
static int zval_deep_eq(ZVal a, ZVal b, int depth) {
    /* All fixed-width integer tags share the i64 payload representation —
     * compare by value so `12i8 == 12` holds. */
    if (a.tag != b.tag) {
        int ai = a.tag >= ZV_INT && a.tag <= ZV_U128;
        int bi = b.tag >= ZV_INT && b.tag <= ZV_U128;
        if (ai && bi) return a.payload == b.payload;
        return 0;
    }
    if (depth > 32) return a.payload == b.payload;
    switch (a.tag) {
        case ZV_STR: return zrt_str_eq(a, b);
        case ZV_FLOAT: case ZV_DOUBLE: {
            double x = to_f64(a), y = to_f64(b);
            return x == y;
        }
        case ZV_ARRAY: {
            if (a.payload == b.payload) return 1;
            ZArr *x = (ZArr *)(intptr_t)a.payload;
            ZArr *y = (ZArr *)(intptr_t)b.payload;
            if (x->len != y->len) return 0;
            for (int64_t i = 0; i < x->len; i++)
                if (!zval_deep_eq(x->data[i], y->data[i], depth + 1)) return 0;
            return 1;
        }
        case ZV_STRUCT: {
            if (a.payload == b.payload) return 1;
            ZStruct *x = (ZStruct *)(intptr_t)a.payload;
            ZStruct *y = (ZStruct *)(intptr_t)b.payload;
            if (x->type_id != y->type_id || x->nfields != y->nfields) return 0;
            for (int64_t i = 0; i < x->nfields; i++)
                if (!zval_deep_eq(x->fields[i], y->fields[i], depth + 1)) return 0;
            return 1;
        }
        case ZV_ENUM: {
            if (a.payload == b.payload) return 1;
            ZEnum *x = (ZEnum *)(intptr_t)a.payload;
            ZEnum *y = (ZEnum *)(intptr_t)b.payload;
            if (x->enum_id != y->enum_id || x->variant != y->variant ||
                x->npayload != y->npayload) return 0;
            for (int64_t i = 0; i < x->npayload; i++)
                if (!zval_deep_eq(x->payload[i], y->payload[i], depth + 1)) return 0;
            return 1;
        }
        case ZV_TUPLE: {
            if (a.payload == b.payload) return 1;
            ZTuple *x = (ZTuple *)(intptr_t)a.payload;
            ZTuple *y = (ZTuple *)(intptr_t)b.payload;
            if (x->n != y->n) return 0;
            for (int64_t i = 0; i < x->n; i++)
                if (!zval_deep_eq(x->items[i], y->items[i], depth + 1)) return 0;
            return 1;
        }
        default: return a.payload == b.payload;
    }
}

ZVal zrt_eq(ZVal a, ZVal b) {
    int eq = zval_deep_eq(a, b, 0);
    ZVal v = { ZV_BOOL, 0, eq };
    return v;
}
ZVal zrt_ne(ZVal a, ZVal b) { ZVal v = zrt_eq(a, b); v.payload = !v.payload; return v; }
ZVal zrt_lt(ZVal a, ZVal b) { ZVal v = { ZV_BOOL, 0, cmp_vals(a, b) < 0 }; return v; }
ZVal zrt_le(ZVal a, ZVal b) { ZVal v = { ZV_BOOL, 0, cmp_vals(a, b) <= 0 }; return v; }
ZVal zrt_gt(ZVal a, ZVal b) { ZVal v = { ZV_BOOL, 0, cmp_vals(a, b) > 0 }; return v; }
ZVal zrt_ge(ZVal a, ZVal b) { ZVal v = { ZV_BOOL, 0, cmp_vals(a, b) >= 0 }; return v; }

ZVal zrt_band(ZVal a, ZVal b) { ZVal v = { ZV_INT, 0, to_i64(a) & to_i64(b) }; return v; }
ZVal zrt_bor (ZVal a, ZVal b) { ZVal v = { ZV_INT, 0, to_i64(a) | to_i64(b) }; return v; }
ZVal zrt_bxor(ZVal a, ZVal b) { ZVal v = { ZV_INT, 0, to_i64(a) ^ to_i64(b) }; return v; }
ZVal zrt_shl (ZVal a, ZVal b) { ZVal v = { ZV_INT, 0, (int64_t)((uint64_t)to_i64(a) << (to_i64(b) & 63)) }; return v; }
ZVal zrt_shr (ZVal a, ZVal b) { ZVal v = { ZV_INT, 0, to_i64(a) >> (to_i64(b) & 63) }; return v; }

int64_t zrt_truthy(ZVal v) {
    switch (v.tag) {
        case ZV_VOID: case ZV_NULL: return 0;
        case ZV_BOOL: return v.payload != 0;
        case ZV_CHAR: return v.payload != 0;
        case ZV_INT: case ZV_I8: case ZV_I16: case ZV_I32: case ZV_I64: case ZV_I128:
        case ZV_U8: case ZV_U16: case ZV_U32: case ZV_U64: case ZV_U128:
            return v.payload != 0;
        case ZV_FLOAT: { uint32_t b = (uint32_t)v.payload; float f; memcpy(&f, &b, 4); return f != 0.0f; }
        case ZV_DOUBLE: { double d; memcpy(&d, &v.payload, 8); return d != 0.0; }
        case ZV_STR: return ((ZStr *)(intptr_t)v.payload)->len > 0;
        default: return 1;
    }
}

int64_t zrt_is_int(ZVal v)   { return is_int_tag(v.tag) && !is_float_tag(v.tag); }
int64_t zrt_is_float(ZVal v) { return is_float_tag(v.tag); }

int64_t zrt_strcmp(ZVal a, ZVal b) {
    ZStr *x = (ZStr *)(intptr_t)a.payload;
    ZStr *y = (ZStr *)(intptr_t)b.payload;
    int64_t n = x->len < y->len ? x->len : y->len;
    int c = n > 0 ? memcmp(x->data, y->data, (size_t)n) : 0;
    if (c != 0) return c;
    return (x->len > y->len) - (x->len < y->len);
}

/* ---------- stringify ---------- */

static void sb_putn(char **buf, size_t *len, size_t *cap, const char *s, size_t n) {
    if (*len + n + 1 > *cap) {
        while (*len + n + 1 > *cap) *cap = *cap ? *cap * 2 : 64;
        *buf = (char *)zrt_realloc(*buf, *cap);
    }
    memcpy(*buf + *len, s, n);
    *len += n;
    (*buf)[*len] = 0;
}
static void sb_puts(char **buf, size_t *len, size_t *cap, const char *s) {
    sb_putn(buf, len, cap, s, strlen(s));
}
static void sb_puti(char **buf, size_t *len, size_t *cap, int64_t v) {
    char tmp[32];
    int n = snprintf(tmp, sizeof tmp, "%lld", (long long)v);
    sb_putn(buf, len, cap, tmp, (size_t)n);
}
static void sb_putf(char **buf, size_t *len, size_t *cap, double v, int is_f32) {
    char tmp[64];
    if (isnan(v)) { sb_puts(buf, len, cap, "nan"); return; }
    if (isinf(v)) { sb_puts(buf, len, cap, v < 0 ? "-inf" : "inf"); return; }
    int n;
    if (is_f32) n = snprintf(tmp, sizeof tmp, "%.9g", (double)(float)v);
    else n = snprintf(tmp, sizeof tmp, "%.17g", v);
    sb_putn(buf, len, cap, tmp, (size_t)n);
    /* ensure a decimal point so doubles don't print as bare ints */
    if (!is_f32 && n > 0 && !strchr(tmp, '.') && !strchr(tmp, 'e') &&
        !strchr(tmp, 'E') && !strchr(tmp, 'n') && !strchr(tmp, 'i')) {
        sb_puts(buf, len, cap, ".0");
    }
}

static void stringify_into(ZVal v, char **buf, size_t *len, size_t *cap, int depth);

static void stringify_aggregate(ZVal v, char **buf, size_t *len, size_t *cap, int depth) {
    if (depth > 8) { sb_puts(buf, len, cap, "…"); return; }
    switch (v.tag) {
        case ZV_ARRAY: {
            ZArr *a = (ZArr *)(intptr_t)v.payload;
            sb_putn(buf, len, cap, "[", 1);
            for (int64_t i = 0; i < a->len; i++) {
                if (i) sb_puts(buf, len, cap, ", ");
                stringify_into(a->data[i], buf, len, cap, depth + 1);
            }
            sb_putn(buf, len, cap, "]", 1);
            break;
        }
        case ZV_TUPLE: {
            ZTuple *t = (ZTuple *)(intptr_t)v.payload;
            sb_putn(buf, len, cap, "(", 1);
            for (int64_t i = 0; i < t->n; i++) {
                if (i) sb_puts(buf, len, cap, ", ");
                stringify_into(t->items[i], buf, len, cap, depth + 1);
            }
            sb_putn(buf, len, cap, ")", 1);
            break;
        }
        case ZV_STRUCT: {
            ZStruct *s = (ZStruct *)(intptr_t)v.payload;
            char hdr[64];
            int n = snprintf(hdr, sizeof hdr, "Struct#%lld{", (long long)s->type_id);
            sb_putn(buf, len, cap, hdr, (size_t)n);
            for (int64_t i = 0; i < s->nfields; i++) {
                if (i) sb_puts(buf, len, cap, ", ");
                stringify_into(s->fields[i], buf, len, cap, depth + 1);
            }
            sb_putn(buf, len, cap, "}", 1);
            break;
        }
        case ZV_ENUM: {
            ZEnum *e = (ZEnum *)(intptr_t)v.payload;
            if (e->enum_id == INT64_C(0xFFFFFFFF) || e->enum_id == INT64_C(0xFFFFFFFE)) {
                // Option / Result sentinels
                const char *names[2][2];
                if (e->enum_id == INT64_C(0xFFFFFFFF)) {
                    names[0][0] = "Some"; names[0][1] = "(";
                    names[1][0] = "None"; names[1][1] = "";
                } else {
                    names[0][0] = "Ok"; names[0][1] = "(";
                    names[1][0] = "Err"; names[1][1] = "(";
                }
                if (e->variant == 1 && e->enum_id == INT64_C(0xFFFFFFFF)) {
                    sb_puts(buf, len, cap, "None");
                    break;
                }
                sb_puts(buf, len, cap, names[e->variant][0]);
                if (e->npayload > 0) {
                    sb_putn(buf, len, cap, names[e->variant][1], strlen(names[e->variant][1]));
                    for (int64_t i = 0; i < e->npayload; i++) {
                        if (i) sb_puts(buf, len, cap, ", ");
                        stringify_into(e->payload[i], buf, len, cap, depth + 1);
                    }
                    sb_putn(buf, len, cap, ")", 1);
                }
                break;
            }
            char hdr[64];
            int n = snprintf(hdr, sizeof hdr, "Enum#%lld.V%lld(", (long long)e->enum_id, (long long)e->variant);
            sb_putn(buf, len, cap, hdr, (size_t)n);
            for (int64_t i = 0; i < e->npayload; i++) {
                if (i) sb_puts(buf, len, cap, ", ");
                stringify_into(e->payload[i], buf, len, cap, depth + 1);
            }
            sb_putn(buf, len, cap, ")", 1);
            break;
        }
        case ZV_FUNC: sb_puts(buf, len, cap, "<function>"); break;
        case ZV_NULL: sb_puts(buf, len, cap, "null"); break;
        default: sb_puts(buf, len, cap, "<value>"); break;
    }
}

static void stringify_into(ZVal v, char **buf, size_t *len, size_t *cap, int depth) {
    switch (v.tag) {
        case ZV_STR: {
            ZStr *s = (ZStr *)(intptr_t)v.payload;
            sb_putn(buf, len, cap, s->data, (size_t)s->len);
            break;
        }
        case ZV_BOOL: sb_puts(buf, len, cap, v.payload ? "true" : "false"); break;
        case ZV_CHAR: {
            /* encode codepoint as UTF-8 */
            char tmp[8]; int n = 0;
            uint32_t cp = (uint32_t)v.payload;
            if (cp < 0x80) { tmp[n++] = (char)cp; }
            else if (cp < 0x800) { tmp[n++] = (char)(0xC0 | (cp >> 6)); tmp[n++] = (char)(0x80 | (cp & 0x3F)); }
            else if (cp < 0x10000) { tmp[n++] = (char)(0xE0 | (cp >> 12)); tmp[n++] = (char)(0x80 | ((cp >> 6) & 0x3F)); tmp[n++] = (char)(0x80 | (cp & 0x3F)); }
            else { tmp[n++] = (char)(0xF0 | (cp >> 18)); tmp[n++] = (char)(0x80 | ((cp >> 12) & 0x3F)); tmp[n++] = (char)(0x80 | ((cp >> 6) & 0x3F)); tmp[n++] = (char)(0x80 | (cp & 0x3F)); }
            sb_putn(buf, len, cap, tmp, (size_t)n);
            break;
        }
        case ZV_FLOAT: { uint32_t b = (uint32_t)v.payload; float f; memcpy(&f, &b, 4); sb_putf(buf, len, cap, (double)f, 1); break; }
        case ZV_DOUBLE: { double d; memcpy(&d, &v.payload, 8); sb_putf(buf, len, cap, d, 0); break; }
        case ZV_INT: case ZV_I8: case ZV_I16: case ZV_I32: case ZV_I64: case ZV_I128:
        case ZV_U8: case ZV_U16: case ZV_U32: case ZV_U64: case ZV_U128:
            sb_puti(buf, len, cap, v.payload); break;
        case ZV_VOID: sb_puts(buf, len, cap, "void"); break;
        default: stringify_aggregate(v, buf, len, cap, depth); break;
    }
}

ZVal zrt_str_from_val(ZVal v) {
    char *buf = NULL; size_t len = 0, cap = 0;
    stringify_into(v, &buf, &len, &cap, 0);
    if (!buf) buf = (char *)zrt_alloc(1), buf[0] = 0;
    ZVal r = zrt_str_new_len(buf, (int64_t)len);
    free(buf);
    return r;
}

/* ---------- IO ---------- */

static void print_val(ZVal v, FILE *f, int newline) {
    ZVal s = (v.tag == ZV_STR) ? v : zrt_str_from_val(v);
    ZStr *zs = (ZStr *)(intptr_t)s.payload;
    fwrite(zs->data, 1, (size_t)zs->len, f);
    if (newline) fputc('\n', f);
    fflush(f);
}

void zrt_print(ZVal v)   { print_val(v, stdout, 0); }
void zrt_println(ZVal v) { print_val(v, stdout, 1); }
void zrt_eprint(ZVal v)  { print_val(v, stderr, 0); }
void zrt_eprintln(ZVal v){ print_val(v, stderr, 1); }
void zrt_newline(void)  { fputc('\n', stdout); }
void zrt_enewline(void) { fputc('\n', stderr); }

ZVal zrt_read_line(void) {
    char *line = NULL; size_t cap = 0; ssize_t n = getline(&line, &cap, stdin);
    if (n < 0) { free(line); return zrt_str_new(""); }
    while (n > 0 && (line[n-1] == '\n' || line[n-1] == '\r')) line[--n] = 0;
    ZVal v = zrt_str_new_len(line, n);
    free(line);
    return v;
}

void zrt_exit(int64_t code) { exit((int)code); }

void zrt_assert(ZVal cond, ZVal msg) {
    if (!zrt_truthy(cond)) {
        ZVal s = zrt_str_from_val(msg);
        ZStr *zs = (ZStr *)(intptr_t)s.payload;
        fprintf(stderr, "assertion failed: %.*s\n", (int)zs->len, zs->data);
        exit(134);
    }
}

ZVal zrt_typeof(ZVal v) {
    const char *names[] = {
        "void","bool","char","int","i8","i16","i32","i64","i128",
        "u8","u16","u32","u64","u128","float","double","string","array",
        "struct","enum","tuple","function","null","range"
    };
    int t = v.tag;
    if (t < 0 || t > ZV_RANGE) t = ZV_VOID;
    return zrt_str_new(names[t]);
}

/* ---- extended array/string helpers ---- */

ZVal zrt_arr_pop(ZVal a) {
    if (a.tag != ZV_ARRAY) return zrt_null();
    ZArr *ar = (ZArr *)(intptr_t)a.payload;
    if (ar->len <= 0) return zrt_null();
    ZVal v = ar->data[--ar->len];
    return v;
}

ZVal zrt_arr_contains(ZVal a, ZVal v) {
    if (a.tag != ZV_ARRAY) { ZVal r = { ZV_BOOL, 0, 0 }; return r; }
    ZArr *ar = (ZArr *)(intptr_t)a.payload;
    for (int64_t i = 0; i < ar->len; i++) {
        if (zrt_eq(ar->data[i], v).payload) { ZVal r = { ZV_BOOL, 0, 1 }; return r; }
    }
    ZVal r = { ZV_BOOL, 0, 0 }; return r;
}

ZVal zrt_str_chars(ZVal s) {
    ZVal arr = zrt_array_new();
    if (s.tag != ZV_STR) { ZVal t = zrt_str_from_val(s); s = t; }
    ZStr *x = (ZStr *)(intptr_t)s.payload;
    const char *d = x->data;
    int64_t i = 0;
    while (i < x->len) {
        /* decode one UTF-8 codepoint */
        unsigned char c = (unsigned char)d[i];
        uint32_t cp; int n;
        if (c < 0x80) { cp = c; n = 1; }
        else if ((c & 0xE0) == 0xC0) { cp = c & 0x1F; n = 2; }
        else if ((c & 0xF0) == 0xE0) { cp = c & 0x0F; n = 3; }
        else { cp = c & 0x07; n = 4; }
        for (int k = 1; k < n && i + k < x->len; k++)
            cp = (cp << 6) | ((unsigned char)d[i+k] & 0x3F);
        i += n;
        ZVal cv = { ZV_CHAR, 0, (int64_t)cp };
        ZVal *ap = &arr;
        zrt_arr_push(ap, cv);
    }
    return arr;
}

/* Tag-dispatching contains: substring for strings, element for arrays. */
ZVal zrt_contains(ZVal a, ZVal b) {
    if (a.tag == ZV_STR && b.tag == ZV_STR) return zrt_str_contains(a, b);
    if (a.tag == ZV_ARRAY) return zrt_arr_contains(a, b);
    ZVal r = { ZV_BOOL, 0, 0 };
    return r;
}

ZVal zrt_starts_with(ZVal s, ZVal p) {
    ZVal r = { ZV_BOOL, 0, 0 };
    if (s.tag != ZV_STR || p.tag != ZV_STR) return r;
    ZStr *x = (ZStr *)(intptr_t)s.payload;
    ZStr *y = (ZStr *)(intptr_t)p.payload;
    if (y->len > x->len) return r;
    r.payload = (y->len == 0 || memcmp(x->data, y->data, (size_t)y->len) == 0) ? 1 : 0;
    return r;
}

ZVal zrt_ends_with(ZVal s, ZVal p) {
    ZVal r = { ZV_BOOL, 0, 0 };
    if (s.tag != ZV_STR || p.tag != ZV_STR) return r;
    ZStr *x = (ZStr *)(intptr_t)s.payload;
    ZStr *y = (ZStr *)(intptr_t)p.payload;
    if (y->len > x->len) return r;
    r.payload = (y->len == 0 ||
                 memcmp(x->data + x->len - y->len, y->data, (size_t)y->len) == 0) ? 1 : 0;
    return r;
}

ZVal zrt_str_contains(ZVal s, ZVal sub) {
    ZVal r = { ZV_BOOL, 0, 0 };
    if (s.tag != ZV_STR || sub.tag != ZV_STR) return r;
    ZStr *x = (ZStr *)(intptr_t)s.payload;
    ZStr *y = (ZStr *)(intptr_t)sub.payload;
    if (y->len == 0) { r.payload = 1; return r; }
    if (y->len > x->len) return r;
    for (int64_t i = 0; i + y->len <= x->len; i++) {
        if (memcmp(x->data + i, y->data, (size_t)y->len) == 0) { r.payload = 1; return r; }
    }
    return r;
}

static ZVal str_transform(ZVal s, int mode) { /* 0=upper 1=lower 2=trim */
    if (s.tag != ZV_STR) { ZVal t = zrt_str_from_val(s); s = t; }
    ZStr *x = (ZStr *)(intptr_t)s.payload;
    const char *d = x->data;
    int64_t n = x->len, start = 0, end = n;
    if (mode == 2) {
        while (start < end && (d[start] == ' ' || d[start] == '\t' || d[start] == '\n' || d[start] == '\r')) start++;
        while (end > start && (d[end-1] == ' ' || d[end-1] == '\t' || d[end-1] == '\n' || d[end-1] == '\r')) end--;
    }
    ZVal r = zrt_str_new_len(d + start, end - start);
    if (mode != 2) {
        ZStr *z = (ZStr *)(intptr_t)r.payload;
        for (int64_t i = 0; i < z->len; i++) {
            unsigned char c = (unsigned char)z->data[i];
            if (mode == 0 && c >= 'a' && c <= 'z') z->data[i] = (char)(c - 32);
            if (mode == 1 && c >= 'A' && c <= 'Z') z->data[i] = (char)(c + 32);
        }
    }
    return r;
}

ZVal zrt_str_upper(ZVal s) { return str_transform(s, 0); }
ZVal zrt_str_lower(ZVal s) { return str_transform(s, 1); }
ZVal zrt_str_trim(ZVal s)  { return str_transform(s, 2); }

int64_t zrt_len(ZVal v) {
    switch (v.tag) {
        case ZV_ARRAY: return ((ZArr *)(intptr_t)v.payload)->len;
        case ZV_STR: {
            if (((ZStr *)(intptr_t)v.payload)->len < 0) return 0;
            /* count codepoints */
            ZVal chars = zrt_str_chars(v);
            int64_t n = ((ZArr *)(intptr_t)chars.payload)->len;
            return n;
        }
        case ZV_TUPLE: return ((ZTuple *)(intptr_t)v.payload)->n;
        default: return 0;
    }
}

/* Dynamic method dispatch for generic/dynamic receivers (`x.m(...)`
 * where the receiver type is a type parameter or `dyn`). `name` is a
 * string ZVal; `args`/`nargs` are the call arguments (excluding the
 * receiver and the name). Returns zrt_void() for unknown methods. */
ZVal zrt_dyn_method(ZVal recv, ZVal name, ZVal *args, int64_t nargs) {
    const char *m = "";
    int64_t mlen = 0;
    if (name.tag == ZV_STR) {
        ZStr *s = (ZStr *)(intptr_t)name.payload;
        m = s->data;
        mlen = s->len;
    }
#define ZM(n) (mlen == (int64_t)(sizeof(n) - 1) && memcmp(m, n, sizeof(n) - 1) == 0)
    ZVal a0 = nargs > 0 ? args[0] : zrt_null();
    ZVal a1 = nargs > 1 ? args[1] : zrt_null();
    if (ZM("len") || ZM("length")) return zrt_int(zrt_len(recv));
    if (ZM("is_empty")) return zrt_bool(zrt_len(recv) == 0);
    if (ZM("push")) { ZVal t = recv; zrt_arr_push(&t, a0); return zrt_void(); }
    if (ZM("pop")) return zrt_arr_pop(recv);
    if (ZM("first") || ZM("last")) {
        int64_t n = zrt_len(recv);
        if (n <= 0) {
            ZVal e = zrt_enum_new(ZOPT_ID, ZOPT_NONE, 0);
            return e;
        }
        ZVal idx = zrt_int(ZM("first") ? 0 : n - 1);
        ZVal elem = zrt_index(recv, idx);
        ZVal e = zrt_enum_new(ZOPT_ID, ZOPT_SOME, 1);
        ((ZEnum *)(intptr_t)e.payload)->payload[0] = elem;
        return e;
    }
    if (ZM("contains")) return zrt_bool(zrt_contains(recv, a0).payload != 0);
    if (ZM("clear")) {
        if (recv.tag == ZV_ARRAY) {
            ZArr *a = (ZArr *)(intptr_t)recv.payload;
            a->len = 0;
        }
        return zrt_void();
    }
    if (ZM("repeat")) return zrt_str_repeat(recv, a0.payload);
    if (ZM("to_upper")) {
        if (recv.tag == ZV_CHAR) return zrt_char_upper(recv);
        return zrt_str_upper(recv);
    }
    if (ZM("to_lower")) {
        if (recv.tag == ZV_CHAR) return zrt_char_lower(recv);
        return zrt_str_lower(recv);
    }
    if (ZM("trim")) return zrt_str_trim(recv);
    if (ZM("starts_with")) return zrt_starts_with(recv, a0);
    if (ZM("ends_with")) return zrt_ends_with(recv, a0);
    if (ZM("to_string") || ZM("str") || ZM("stringify"))
        return zrt_str_from_val(recv);
    if (ZM("is_some") || ZM("is_none") || ZM("is_ok") || ZM("is_err")) {
        int64_t eid, want;
        if (ZM("is_some")) { eid = ZOPT_ID; want = ZOPT_SOME; }
        else if (ZM("is_none")) { eid = ZOPT_ID; want = ZOPT_NONE; }
        else if (ZM("is_ok")) { eid = ZRES_ID; want = 0; }
        else { eid = ZRES_ID; want = 1; }
        return zrt_bool(zrt_is_variant(recv, eid, want).payload != 0);
    }
    if (ZM("unwrap")) return zrt_unwrap(recv);
    if (ZM("unwrap_or")) return zrt_unwrap_or(recv, a0);
    if (ZM("is_digit") || ZM("is_alpha") || ZM("is_alnum") ||
        ZM("is_whitespace") || ZM("is_upper") || ZM("is_lower")) {
        int64_t kind = ZM("is_digit") ? 0 : ZM("is_alpha") ? 1 :
                       ZM("is_alnum") ? 2 : ZM("is_whitespace") ? 3 :
                       ZM("is_upper") ? 4 : 5;
        return zrt_char_is(recv, kind);
    }
#undef ZM
    return zrt_void();
}

/* ---------- concurrency primitives ---------- */

#include <pthread.h>
#include <time.h>
#include <unistd.h>

typedef struct ZTask {
    pthread_t th;
    int started;
    int done;
    ZVal fn;
    ZVal result;
} ZTask;

static void *zrt_task_main(void *p) {
    ZTask *t = (ZTask *)p;
    t->result = zrt_invoke(t->fn, NULL, 0);
    t->done = 1;
    return NULL;
}

/* spawn(fn) -> task handle (int payload = ZTask*) */
ZVal zrt_spawn(ZVal fn) {
    ZTask *t = (ZTask *)zrt_alloc(sizeof(ZTask));
    memset(t, 0, sizeof(*t));
    t->fn = fn;
    t->result = zrt_void();
    if (pthread_create(&t->th, NULL, zrt_task_main, t) == 0) {
        t->started = 1;
    } else {
        t->done = 1;
    }
    ZVal h = { ZV_INT, 0, (int64_t)(intptr_t)t };
    return h;
}

/* join(handle) -> task result (waits for completion) */
ZVal zrt_join(ZVal h) {
    ZTask *t = (ZTask *)(intptr_t)h.payload;
    if (t == NULL) return zrt_void();
    if (t->started && !t->done) pthread_join(t->th, NULL);
    ZVal r = t->result;
    free(t);
    return r;
}

/* sleep(milliseconds) */
void zrt_sleep(int64_t ms) {
    if (ms <= 0) return;
    struct timespec ts;
    ts.tv_sec = ms / 1000;
    ts.tv_nsec = (ms % 1000) * 1000000L;
    nanosleep(&ts, NULL);
}

/* ---------- channels ---------- */

static ZChan *zrt_chan_ptr(ZVal ch) {
    if (ch.tag != ZV_CHAN) return NULL;
    return (ZChan *)(intptr_t)ch.payload;
}

ZVal zrt_chan_new(int64_t cap) {
    ZChan *c = (ZChan *)zrt_alloc(sizeof(ZChan));
    memset(c, 0, sizeof(*c));
    pthread_mutex_init(&c->mu, NULL);
    pthread_cond_init(&c->not_empty, NULL);
    pthread_cond_init(&c->not_full, NULL);
    c->cap = cap;
    c->alloc = cap > 0 ? cap : 16;
    c->buf = (ZVal *)zrt_alloc(sizeof(ZVal) * (size_t)c->alloc);
    ZVal v = { ZV_CHAN, 0, (int64_t)(intptr_t)c };
    return v;
}

/* Ensure room for one more element at index (head+len)%alloc (unbounded)
 * or (head+len)%cap (bounded ring). Returns 0 on success. */
static int zrt_chan_reserve(ZChan *c) {
    if (c->cap > 0) return 1; /* bounded: caller checks len < cap */
    if (c->head + c->len < c->alloc) return 1;
    if (c->head > 0) {
        /* compact: move live elements to the front */
        memmove(c->buf, c->buf + c->head, sizeof(ZVal) * (size_t)c->len);
        c->head = 0;
        return 1;
    }
    int64_t nalloc = c->alloc * 2;
    ZVal *nb = (ZVal *)zrt_alloc(sizeof(ZVal) * (size_t)nalloc);
    memcpy(nb, c->buf, sizeof(ZVal) * (size_t)c->len);
    free(c->buf);
    c->buf = nb;
    c->alloc = nalloc;
    return 1;
}

static void zrt_chan_push_locked(ZChan *c, ZVal v) {
    int64_t idx = (c->head + c->len) % c->alloc;
    c->buf[idx] = v;
    c->len++;
}

static ZVal zrt_chan_pop_locked(ZChan *c) {
    ZVal v = c->buf[c->head];
    c->head = (c->head + 1) % c->alloc;
    c->len--;
    return v;
}

ZVal zrt_chan_send(ZVal ch, ZVal v) {
    ZChan *c = zrt_chan_ptr(ch);
    if (!c) return zrt_void();
    pthread_mutex_lock(&c->mu);
    while (!c->closed && c->cap > 0 && c->len >= c->cap) {
        pthread_cond_wait(&c->not_full, &c->mu);
    }
    if (!c->closed) {
        zrt_chan_reserve(c);
        zrt_chan_push_locked(c, v);
        pthread_cond_signal(&c->not_empty);
    }
    pthread_mutex_unlock(&c->mu);
    return zrt_void();
}

ZVal zrt_chan_recv(ZVal ch) {
    ZChan *c = zrt_chan_ptr(ch);
    if (!c) return zrt_null();
    pthread_mutex_lock(&c->mu);
    while (!c->closed && c->len == 0) {
        pthread_cond_wait(&c->not_empty, &c->mu);
    }
    ZVal r;
    if (c->len > 0) {
        r = zrt_chan_pop_locked(c);
        pthread_cond_signal(&c->not_full);
    } else {
        r = zrt_null(); /* closed and drained */
    }
    pthread_mutex_unlock(&c->mu);
    return r;
}

ZVal zrt_chan_try_recv(ZVal ch) {
    ZChan *c = zrt_chan_ptr(ch);
    if (!c) return zrt_null();
    pthread_mutex_lock(&c->mu);
    ZVal r = zrt_null();
    if (c->len > 0) {
        r = zrt_chan_pop_locked(c);
        pthread_cond_signal(&c->not_full);
    }
    pthread_mutex_unlock(&c->mu);
    return r;
}

void zrt_chan_close(ZVal ch) {
    ZChan *c = zrt_chan_ptr(ch);
    if (!c) return;
    pthread_mutex_lock(&c->mu);
    c->closed = 1;
    pthread_cond_broadcast(&c->not_empty);
    pthread_cond_broadcast(&c->not_full);
    pthread_mutex_unlock(&c->mu);
}

/* ---------- mutexes ---------- */

static ZMutex *zrt_mutex_ptr(ZVal m) {
    if (m.tag != ZV_MUTEX) return NULL;
    return (ZMutex *)(intptr_t)m.payload;
}

ZVal zrt_mutex_new(void) {
    ZMutex *m = (ZMutex *)zrt_alloc(sizeof(ZMutex));
    pthread_mutex_init(&m->mu, NULL);
    ZVal v = { ZV_MUTEX, 0, (int64_t)(intptr_t)m };
    return v;
}

void zrt_mutex_acquire(ZVal m) {
    ZMutex *p = zrt_mutex_ptr(m);
    if (p) pthread_mutex_lock(&p->mu);
}

void zrt_mutex_release(ZVal m) {
    ZMutex *p = zrt_mutex_ptr(m);
    if (p) pthread_mutex_unlock(&p->mu);
}

int64_t zrt_mutex_try_acquire(ZVal m) {
    ZMutex *p = zrt_mutex_ptr(m);
    if (!p) return 0;
    return pthread_mutex_trylock(&p->mu) == 0 ? 1 : 0;
}

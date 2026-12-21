/* Zedora runtime (zrt) — value model and core services.
 *
 * Every Zedora value is a `ZVal`: a 16-byte { i32 tag, i64 payload } pair
 * passed in two registers. Scalars are stored inline in the payload;
 * aggregates (string, array, struct, enum, tuple, closure) are pointers
 * to heap objects with the layouts below. Generated LLVM IR mirrors these
 * layouts exactly — keep them in sync with crates/zgen.
 */
#ifndef ZRT_H
#define ZRT_H

#include <stdint.h>
#include <stddef.h>
#include <pthread.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct ZVal {
    int32_t tag;
    int32_t _pad;
    int64_t payload;
} ZVal;

/* Value tags. Keep in sync with crates/zgen/src/lib.rs. */
enum {
    ZV_VOID = 0,
    ZV_BOOL = 1,
    ZV_CHAR = 2,
    ZV_INT  = 3,   /* i64 */
    ZV_I8   = 4, ZV_I16 = 5, ZV_I32 = 6, ZV_I64 = 7, ZV_I128 = 8,
    ZV_U8   = 9, ZV_U16 = 10, ZV_U32 = 11, ZV_U64 = 12, ZV_U128 = 13,
    ZV_FLOAT = 14, /* f32 bits in payload */
    ZV_DOUBLE = 15,/* f64 bits in payload */
    ZV_STR   = 16,
    ZV_ARRAY = 17,
    ZV_STRUCT= 18,
    ZV_ENUM  = 19,
    ZV_TUPLE = 20,
    ZV_FUNC  = 21, /* closure: payload = trampoline fn pointer */
    ZV_NULL  = 22,
    ZV_RANGE = 23,
    ZV_CHAN  = 24, /* payload = ZChan* */
    ZV_MUTEX = 25  /* payload = ZMutex* */
};

/* Heap object layouts (all pointers are to these structs). */
typedef struct ZStr   { int64_t len, cap; char *data; } ZStr;
typedef struct ZArr   { int64_t len, cap; ZVal *data; } ZArr;
typedef struct ZStruct{ int64_t type_id, nfields; ZVal *fields; } ZStruct;
typedef struct ZEnum  { int64_t enum_id, variant, npayload; ZVal *payload; } ZEnum;
typedef struct ZTuple { int64_t n; ZVal *items; } ZTuple;
typedef struct ZRange { int64_t start, end, inclusive; } ZRange;
/* Closure: trampoline ptr + captured environment (ZVal array). */
typedef struct ZClosure { int64_t tramp; int64_t nenv; ZVal *env; } ZClosure;
/* ZFunc payload points to a ZClosure. */

/* Channel: bounded ring buffer (cap > 0) or growable queue (cap <= 0). */
typedef struct ZChan {
    pthread_mutex_t mu;
    pthread_cond_t not_empty;
    pthread_cond_t not_full;
    ZVal *buf;          /* ring when bounded, queue otherwise */
    int64_t cap;        /* > 0 bounded capacity; <= 0 unbounded */
    int64_t alloc;      /* allocated slots in buf */
    int64_t head, len;  /* head = read offset, len = queued count */
    int closed;
} ZChan;

typedef struct ZMutex {
    pthread_mutex_t mu;
} ZMutex;

/* Reserved enum ids for Option/Result. */
#define ZOPT_ID  4294967295LL
#define ZRES_ID  4294967294LL
#define ZOPT_SOME 0
#define ZOPT_NONE 1
#define ZRES_OK   0
#define ZRES_ERR  1

/* ---- constructors ---- */
ZVal zrt_void(void);
ZVal zrt_bool(int64_t v);
ZVal zrt_char(int64_t v);
ZVal zrt_int(int64_t v);
ZVal zrt_float(double v);   /* stores f32 or f64 bits depending on tag used */
ZVal zrt_double(double v);
ZVal zrt_null(void);
ZVal zrt_str_new(const char *s);
ZVal zrt_str_new_len(const char *s, int64_t len);
ZVal zrt_str_from_val(ZVal v);      /* stringify any value */
ZVal zrt_cast(ZVal v, int64_t to_tag); /* `x as T` conversions */
ZVal zrt_array_new(void);
ZVal zrt_array_with_cap(int64_t cap);
ZVal zrt_struct_new(int64_t type_id, int64_t nfields);
ZVal zrt_enum_new(int64_t enum_id, int64_t variant, int64_t npayload);
ZVal zrt_tuple_new(int64_t n);
ZVal zrt_range(int64_t start, int64_t end, int64_t inclusive);
ZVal zrt_func(int64_t tramp_ptr);
ZVal zrt_func_env(int64_t tramp_ptr, ZVal *env, int64_t nenv);
ZVal zrt_invoke(ZVal fn, ZVal *argv, int64_t argc);

/* ---- string ops ---- */
ZVal zrt_str_concat(ZVal a, ZVal b);
ZVal zrt_str_char_at(ZVal s, int64_t i);
ZVal zrt_slice(ZVal v, ZVal lo, ZVal hi, int64_t hi_incl);
ZVal zrt_str_repeat(ZVal s, int64_t n);
ZVal zrt_char_upper(ZVal c);
ZVal zrt_char_lower(ZVal c);
ZVal zrt_char_is(ZVal c, int64_t kind);
ZVal zrt_is_variant(ZVal e, int64_t eid, int64_t var);
ZVal zrt_unwrap(ZVal e);
ZVal zrt_unwrap_or(ZVal e, ZVal dflt);
ZVal zrt_dyn_method(ZVal recv, ZVal name, ZVal *args, int64_t nargs);
int64_t zrt_str_len(ZVal s);
int64_t zrt_str_eq(ZVal a, ZVal b);

/* ---- array ops ---- */
int64_t zrt_arr_len(ZVal a);
int64_t zrt_len(ZVal v);
void   zrt_arr_push(ZVal *a, ZVal v);
ZVal   zrt_index(ZVal c, ZVal i);
void   zrt_index_set(ZVal c, ZVal i, ZVal v);
ZVal   zrt_arr_pop(ZVal a);
ZVal   zrt_arr_contains(ZVal a, ZVal v);
ZVal   zrt_str_chars(ZVal s);
ZVal   zrt_str_contains(ZVal s, ZVal sub);
ZVal   zrt_contains(ZVal a, ZVal b);
ZVal   zrt_starts_with(ZVal s, ZVal p);
ZVal   zrt_ends_with(ZVal s, ZVal p);
ZVal   zrt_str_upper(ZVal s);
ZVal   zrt_str_lower(ZVal s);
ZVal   zrt_str_trim(ZVal s);

/* ---- generic ops (numeric promotion + string concat) ---- */
ZVal zrt_add(ZVal a, ZVal b);
ZVal zrt_sub(ZVal a, ZVal b);
ZVal zrt_mul(ZVal a, ZVal b);
ZVal zrt_div(ZVal a, ZVal b);
ZVal zrt_mod(ZVal a, ZVal b);
ZVal zrt_neg(ZVal a);
ZVal zrt_bnot(ZVal a);
ZVal zrt_not(ZVal a);
ZVal zrt_eq(ZVal a, ZVal b);
ZVal zrt_ne(ZVal a, ZVal b);
ZVal zrt_lt(ZVal a, ZVal b);
ZVal zrt_le(ZVal a, ZVal b);
ZVal zrt_gt(ZVal a, ZVal b);
ZVal zrt_ge(ZVal a, ZVal b);
ZVal zrt_band(ZVal a, ZVal b);
ZVal zrt_bor(ZVal a, ZVal b);
ZVal zrt_bxor(ZVal a, ZVal b);
ZVal zrt_shl(ZVal a, ZVal b);
ZVal zrt_shr(ZVal a, ZVal b);
int64_t zrt_truthy(ZVal v);
int64_t zrt_is_int(ZVal v);
int64_t zrt_is_float(ZVal v);

/* ---- IO / misc ---- */
void   zrt_print(ZVal v);
void   zrt_println(ZVal v);
void   zrt_eprint(ZVal v);
void   zrt_eprintln(ZVal v);
void   zrt_newline(void);
void   zrt_enewline(void);
ZVal   zrt_read_line(void);
void   zrt_exit(int64_t code);
void   zrt_assert(ZVal cond, ZVal msg);
ZVal   zrt_typeof(ZVal v);
int64_t zrt_strcmp(ZVal a, ZVal b);

/* ---- memory ---- */
void  *zrt_alloc(size_t n);
void  *zrt_realloc(void *p, size_t n);

/* panic with message */
void   zrt_panic(const char *msg);
void   zrt_panic_val(ZVal v);

#ifdef __cplusplus
}
#endif
#endif /* ZRT_H */

/* ---- concurrency primitives ---- */
ZVal zrt_spawn(ZVal fn);
ZVal zrt_join(ZVal h);
void zrt_sleep(int64_t ms);

/* channels */
ZVal   zrt_chan_new(int64_t cap);
ZVal   zrt_chan_send(ZVal ch, ZVal v);
ZVal   zrt_chan_recv(ZVal ch);
ZVal   zrt_chan_try_recv(ZVal ch);
void   zrt_chan_close(ZVal ch);

/* mutexes */
ZVal   zrt_mutex_new(void);
void   zrt_mutex_acquire(ZVal m);
void   zrt_mutex_release(ZVal m);
int64_t zrt_mutex_try_acquire(ZVal m);

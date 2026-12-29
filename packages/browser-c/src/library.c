// The functions of C that take a changing number of values, or that are shorter here than in Rust.

#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "assert.h"
#include "ctype.h"
#include "stdio.h"
#include "stdlib.h"
#include "string.h"

// In lib.rs.
size_t browser_write_number(char *to, size_t space, double number, int digits, char kind);
double browser_read_number(const char *text, size_t length);

enum { NUMBER_SPACE = 400 };

int abs(int number) { return number < 0 ? -number : number; }
int toupper(int letter) { return letter >= 'a' && letter <= 'z' ? letter - 'a' + 'A' : letter; }
int tolower(int letter) { return letter >= 'A' && letter <= 'Z' ? letter - 'A' + 'a' : letter; }
int fflush(FILE *file) { return (void)file, 0; }
int printf(const char *format, ...) { return (void)format, 0; }

void *memchr(const void *bytes, int wanted, size_t count) {
    for (const unsigned char *byte = bytes; count > 0; byte++, count--) {
        if (*byte == (unsigned char)wanted) return (void *)byte;
    }
    return NULL;
}

char *strchr(const char *text, int wanted) {
    for (;; text++) {
        if (*text == (char)wanted) return (char *)text;
        if (*text == 0) return NULL;
    }
}

int strncmp(const char *a, const char *b, size_t count) {
    for (; count > 0; a++, b++, count--) {
        if (*a != *b || *a == 0) return (unsigned char)*a - (unsigned char)*b;
    }
    return 0;
}

int strcmp(const char *a, const char *b) { return strncmp(a, b, SIZE_MAX); }

char *strcpy(char *to, const char *from) { return memcpy(to, from, strlen(from) + 1); }

char *strncpy(char *to, const char *from, size_t count) {
    size_t length = 0;
    while (length < count && from[length] != 0) length++;
    memcpy(to, from, length);
    memset(to + length, 0, count - length);
    return to;
}

char *strstr(const char *text, const char *wanted) {
    size_t length = strlen(wanted);
    for (;; text++) {
        if (strncmp(text, wanted, length) == 0) return (char *)text;
        if (*text == 0) return NULL;
    }
}

/// The lists that windows sort are short, so this keeps it simple.
void qsort(void *items, size_t count, size_t size, int (*compare)(const void *, const void *)) {
    char *bytes = items;
    for (size_t place = 1; place < count; place++) {
        for (size_t at = place; at > 0; at--) {
            char *item = bytes + at * size, *before = item - size;
            if (compare(before, item) <= 0) break;
            for (size_t part = 0; part < size; part++) {
                char kept = item[part];
                item[part] = before[part];
                before[part] = kept;
            }
        }
    }
}

// ---- Writing values into text

struct Output {
    char *to;
    size_t space;
    size_t length;
};

static void put(struct Output *output, char letter) {
    // Counts what doesn't fit too, as callers use that to make room.
    if (output->length + 1 < output->space) output->to[output->length] = letter;
    output->length++;
}

static void put_padding(struct Output *output, char letter, int count) {
    for (; count > 0; count--) put(output, letter);
}

/// Write a whole number from its last digit, and return where it starts.
static char *write_whole(char *end, uint64_t number, unsigned base, bool is_upper) {
    const char *digits = is_upper ? "0123456789ABCDEF" : "0123456789abcdef";
    do {
        *--end = digits[number % base];
        number /= base;
    } while (number > 0);
    return end;
}

struct Style {
    bool is_left, has_zeros, has_plus, has_space;
    int width, digits;
};

static void put_part(struct Output *output, struct Style style, const char *sign, const char *text, int length) {
    int zeros = style.has_zeros && !style.is_left ? 0 : -1;
    int empty = style.width - (int)strlen(sign) - length;
    if (!style.is_left && zeros < 0) put_padding(output, ' ', empty);
    for (; *sign; sign++) put(output, *sign);
    if (zeros == 0) put_padding(output, '0', empty);
    for (int place = 0; place < length; place++) put(output, text[place]);
    if (style.is_left) put_padding(output, ' ', empty);
}

static const char *sign_of(bool is_negative, struct Style style) {
    if (is_negative) return "-";
    return style.has_plus ? "+" : style.has_space ? " " : "";
}

int vsnprintf(char *to, size_t space, const char *format, va_list values) {
    struct Output output = {to, space, 0};
    char number[NUMBER_SPACE];
    char *end = number + NUMBER_SPACE;
    for (; *format; format++) {
        if (*format != '%') {
            put(&output, *format);
            continue;
        }
        struct Style style = {.digits = -1};
        for (format++;; format++) {
            if (*format == '-') style.is_left = true;
            else if (*format == '0') style.has_zeros = true;
            else if (*format == '+') style.has_plus = true;
            else if (*format == ' ') style.has_space = true;
            else if (*format != '#') break;
        }
        if (*format == '*') {
            style.width = va_arg(values, int);
            format++;
        }
        for (; *format >= '0' && *format <= '9'; format++) style.width = style.width * 10 + *format - '0';
        if (*format == '.') {
            style.digits = 0;
            if (*++format == '*') {
                style.digits = va_arg(values, int);
                format++;
            }
            for (; *format >= '0' && *format <= '9'; format++) style.digits = style.digits * 10 + *format - '0';
        }
        int longs = 0;
        for (;; format++) {
            if (*format == 'l') longs++;
            else if (*format == 'I' && format[1] == '6' && format[2] == '4') longs = 2, format += 2;
            else if (*format != 'h' && *format != 'z' && *format != 't') break;
        }
        switch (*format) {
        case 0:
            format--;
            break;
        case 'd':
        case 'i': {
            int64_t whole = longs > 1 ? va_arg(values, int64_t) : va_arg(values, int);
            char *start = write_whole(end, whole < 0 ? 0 - (uint64_t)whole : (uint64_t)whole, 10, false);
            while (end - start < style.digits && start > number) *--start = '0';
            put_part(&output, style, sign_of(whole < 0, style), start, (int)(end - start));
            break;
        }
        case 'u':
        case 'x':
        case 'X':
        case 'p': {
            uint64_t whole = longs > 1 ? va_arg(values, uint64_t) : va_arg(values, unsigned);
            char *start = write_whole(end, whole, *format == 'u' ? 10 : 16, *format == 'X');
            while (end - start < style.digits && start > number) *--start = '0';
            put_part(&output, style, *format == 'p' ? "0x" : "", start, (int)(end - start));
            break;
        }
        case 'c':
            number[0] = (char)va_arg(values, int);
            style.has_zeros = false;
            put_part(&output, style, "", number, 1);
            break;
        case 's': {
            const char *text = va_arg(values, const char *);
            if (text == NULL) text = "(null)";
            int length = 0;
            while (length != style.digits && text[length] != 0) length++;
            style.has_zeros = false;
            put_part(&output, style, "", text, length);
            break;
        }
        case 'e':
        case 'E':
        case 'f':
        case 'F':
        case 'g':
        case 'G': {
            double real = va_arg(values, double);
            bool is_negative = __builtin_signbit(real);
            int digits = style.digits < 0 ? 6 : style.digits;
            size_t length =
                browser_write_number(number, NUMBER_SPACE, is_negative ? -real : real, digits, *format);
            put_part(&output, style, sign_of(is_negative, style), number, (int)length);
            break;
        }
        default:
            put(&output, *format);
        }
    }
    if (space > 0) to[output.length < space ? output.length : space - 1] = 0;
    return (int)output.length;
}

int snprintf(char *to, size_t space, const char *format, ...) {
    va_list values;
    va_start(values, format);
    int length = vsnprintf(to, space, format, values);
    va_end(values);
    return length;
}

int sprintf(char *to, const char *format, ...) {
    va_list values;
    va_start(values, format);
    int length = vsnprintf(to, INT32_MAX, format, values);
    va_end(values);
    return length;
}

// ---- Reading values from text

static bool is_blank(char letter) { return letter == ' ' || (letter >= '\t' && letter <= '\r'); }

static int digit_of(char letter) {
    if (letter >= '0' && letter <= '9') return letter - '0';
    letter = (char)tolower(letter);
    return letter >= 'a' && letter <= 'f' ? letter - 'a' + 10 : 99;
}

/// Read a whole number of at most `width` letters. Returns where it ends, or nothing without one.
static const char *read_whole(const char *text, int base, int width, int64_t *number) {
    bool is_negative = *text == '-';
    if (*text == '-' || *text == '+') text++, width--;
    const char *start = text;
    uint64_t whole = 0;
    for (; width > 0 && digit_of(*text) < base; text++, width--) whole = whole * base + digit_of(*text);
    *number = (int64_t)(is_negative ? 0 - whole : whole);
    return text == start ? NULL : text;
}

static size_t length_of_real(const char *text) {
    size_t length = 0;
    while ((text[length] >= '0' && text[length] <= '9') || (text[length] && strchr("+-.eE", text[length]))) length++;
    return length;
}

double atof(const char *text) {
    while (is_blank(*text)) text++;
    return browser_read_number(text, length_of_real(text));
}

int atoi(const char *text) {
    int64_t number;
    while (is_blank(*text)) text++;
    return read_whole(text, 10, INT32_MAX, &number) ? (int)number : 0;
}

int sscanf(const char *text, const char *format, ...) {
    const char *start = text;
    int found = 0;
    va_list places;
    va_start(places, format);
    for (; *format; format++) {
        if (is_blank(*format)) {
            while (is_blank(*text)) text++;
            continue;
        }
        if (*format != '%') {
            if (*text++ != *format) break;
            continue;
        }
        int width = 0, longs = 0;
        for (format++; *format >= '0' && *format <= '9'; format++) width = width * 10 + *format - '0';
        for (; *format == 'l' || *format == 'h'; format++) longs += *format == 'l';
        if (*format == 'n') {
            *va_arg(places, int *) = (int)(text - start);
            continue;
        }
        if (*format == 'c') {
            if (*text == 0) break;
            *va_arg(places, char *) = *text++;
            found++;
            continue;
        }
        while (is_blank(*text)) text++;
        if (*format == 'f' || *format == 'g' || *format == 'e') {
            size_t length = length_of_real(text);
            if (length == 0) break;
            double real = browser_read_number(text, length);
            if (longs > 0) *va_arg(places, double *) = real;
            else *va_arg(places, float *) = (float)real;
            text += length;
        } else {
            int64_t whole;
            int base = *format == 'x' || *format == 'X' ? 16 : 10;
            const char *end = read_whole(text, base, width > 0 ? width : INT32_MAX, &whole);
            if (end == NULL) break;
            if (longs > 1) *va_arg(places, int64_t *) = whole;
            else *va_arg(places, int *) = (int)whole;
            text = end;
        }
        found++;
    }
    va_end(places);
    return found;
}

#!/usr/bin/env python3
"""Offline regression test for GM6 AP hotkey state/restore paths."""
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent.parent
source = (ROOT / "linux.c").read_text()
start = source.index("static int gm6_ap_wmi_read_locked")
end = source.index("static int gm6_ap_start(", start)
extracted = source[start:end]

PREFIX = r'''
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef uint8_t u8;
struct device;
struct gm6_state {
    struct device *dev;
    bool ap_owned;
    bool ap_confirmed;
    u8 ap_original;
};

#define dev_err(dev, ...) ((void)(dev))
#define dev_info(dev, ...) ((void)(dev))
static const bool enable_curve = false;
#define CHECK(c) do { if (!(c)) { \
    fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #c); exit(1); \
} } while (0)

static void die(const char *why)
{
    fprintf(stderr, "FAIL: %s\n", why);
    exit(2);
}

static u8 reg741;
static int reads, writes, last_write;
static int read_override;
static int read_error, qualify_error, ecrr_error;
static int read_fe, write_fe;
static int ecrr_hook_reads, ecrr_hook_value;
static int write_failures, write_error, write_apply_on_error;

static void reset_mock(u8 initial)
{
    reg741 = initial;
    reads = writes = 0;
    last_write = -1;
    read_override = -1;
    read_error = qualify_error = ecrr_error = 0;
    read_fe = write_fe = 0;
    ecrr_hook_reads = ecrr_hook_value = 0;
    write_failures = write_error = write_apply_on_error = 0;
}

static int gm6_ecrr(int addr)
{
    if (addr != 0x741)
        die("gm6_ecrr called with wrong address");
    if (ecrr_hook_reads && reads >= ecrr_hook_reads) {
        reg741 = (u8)ecrr_hook_value;
        ecrr_hook_reads = 0;
    }
    return ecrr_error ? ecrr_error : reg741;
}

static int gm6_qualify(void)
{
    return qualify_error;
}

static int gm6_wmi(const u8 *request, u8 *reply)
{
    static const u8 read_req[8] = { 0x41, 0x07, 0, 0, 0, 1, 0, 0 };

    memset(reply, 0, 40);
    if (memcmp(request, read_req, sizeof(read_req)) == 0) {
        reads++;
        if (read_error)
            return read_error;
        if (read_fe) {
            reply[0] = reply[1] = reply[2] = reply[3] = 0xfe;
            return 4;
        }
        reply[0] = read_override >= 0 ? (u8)read_override : reg741;
        return 4;
    }

    if (request[0] != 0x41 || request[1] != 0x07 ||
        request[3] != 0 || request[4] != 0 || request[5] != 0 ||
        request[6] != 0 || request[7] != 0)
        die("unexpected gm6_wmi request bytes");

    writes++;
    last_write = request[2];
    if (write_fe) {
        reply[0] = reply[1] = reply[2] = reply[3] = 0xfe;
        return 4;
    }
    if (write_failures > 0) {
        write_failures--;
        if (write_apply_on_error)
            reg741 = request[2];
        return write_error ? write_error : -EIO;
    }
    reg741 = request[2];
    return 4;
}
'''

SUFFIX = r'''
static void test_enable_preserves_bit7(void)
{
    struct gm6_state s = {0};

    reset_mock(0x80);
    CHECK(gm6_ap_start_locked(&s) == 0);
    CHECK(reg741 == 0x81);
    CHECK(s.ap_owned && s.ap_original == 0x80);
    CHECK(reads == 2 && writes == 1 && last_write == 0x81);

    reset_mock(0x00);
    s = (struct gm6_state){0};
    CHECK(gm6_ap_start_locked(&s) == 0);
    CHECK(reg741 == 0x01);
    CHECK(s.ap_owned && s.ap_original == 0x00);
    CHECK(reads == 2 && writes == 1 && last_write == 0x01);
}

static void test_enable_4_to_5_and_restore(void)
{
    struct gm6_state s = {0};

    reset_mock(0x04);
    CHECK(gm6_ap_start_locked(&s) == 0);
    CHECK(reg741 == 0x05);
    CHECK(s.ap_owned && s.ap_original == 0x04);
    CHECK(reads == 2 && writes == 1 && last_write == 0x05);
    CHECK(gm6_ap_restore_locked(&s) == 0);
    CHECK(reg741 == 0x04 && !s.ap_owned);
    CHECK(writes == 2 && last_write == 0x04);

    s = (struct gm6_state){ .ap_owned = true, .ap_original = 0x04 };
    reset_mock(0x01);
    CHECK(gm6_ap_restore_locked(&s) == -EIO);
    CHECK(reg741 == 0x01 && !s.ap_owned);
    CHECK(reads == 1 && writes == 0);
}

static void test_idempotent_preenabled(void)
{
    const u8 vals[] = { 0x05, 1, 0x81 };
    size_t i;

    for (i = 0; i < sizeof(vals); i++) {
        struct gm6_state s = {0};
        reset_mock(vals[i]);
        CHECK(gm6_ap_start_locked(&s) == 0);
        CHECK(reg741 == vals[i]);
        CHECK(!s.ap_owned);
        CHECK(reads == 1 && writes == 0);
    }
}

static void test_exhaustive_inputs(void)
{
    unsigned int v;

    for (v = 0; v < 256; v++) {
        struct gm6_state s = {0};
        int expected_writes, expected_value;
        int result;

        reset_mock((u8)v);
        result = gm6_ap_start_locked(&s);
        if (v == 0 || v == 0x80 || v == 0x04) {
            expected_value = (int)(v | 1);
            expected_writes = 1;
            CHECK(result == 0);
            CHECK(reg741 == expected_value);
            CHECK(s.ap_owned && s.ap_original == v);
            CHECK(reads == 2 && writes == expected_writes);
        } else if (v == 1 || v == 0x81 || v == 0x05) {
            expected_value = (int)v;
            CHECK(result == 0);
            CHECK(reg741 == expected_value);
            CHECK(!s.ap_owned);
            CHECK(reads == 1 && writes == 0);
        } else {
            expected_value = (int)v;
            CHECK(result == -EINVAL);
            CHECK(reg741 == expected_value);
            CHECK(!s.ap_owned);
            CHECK(reads == 1 && writes == 0);
        }
    }
}

static void test_invalid_values(void)
{
    const u8 vals[] = { 0x02, 0x7f, 0x82, 0xff };
    size_t i;

    for (i = 0; i < sizeof(vals); i++) {
        struct gm6_state s = {0};
        reset_mock(vals[i]);
        CHECK(gm6_ap_start_locked(&s) == -EINVAL);
        CHECK(reg741 == vals[i]);
        CHECK(!s.ap_owned);
        CHECK(reads == 1 && writes == 0);
    }
}

static void test_read_mismatch_and_fe(void)
{
    struct gm6_state s = {0};

    reset_mock(0x00);
    read_override = 1;
    CHECK(gm6_ap_start_locked(&s) == -EIO);
    CHECK(reg741 == 0x00 && !s.ap_owned && writes == 0);

    s = (struct gm6_state){0};
    reset_mock(0x00);
    read_fe = 1;
    CHECK(gm6_ap_start_locked(&s) == -EIO);
    CHECK(reg741 == 0x00 && !s.ap_owned && writes == 0 && reads == 1);

    s = (struct gm6_state){0};
    reset_mock(0x00);
    write_fe = 1;
    CHECK(gm6_ap_start_locked(&s) == -EIO);
    CHECK(reg741 == 0x00 && !s.ap_owned && writes == 1 && reads == 2);
}

static void test_write_error_after_apply(void)
{
    struct gm6_state s = {0};

    reset_mock(0x80);
    write_failures = 1;
    write_error = -EIO;
    write_apply_on_error = 1;
    CHECK(gm6_ap_start_locked(&s) == -EIO);
    CHECK(reg741 == 0x80);
    CHECK(!s.ap_owned);
    CHECK(writes == 2 && last_write == 0x80);
    CHECK(reads == 3);
}

static void test_restore_ownership_and_no_clobber(void)
{
    struct gm6_state s = {0};
    int r, w;

    reset_mock(0x80);
    CHECK(gm6_ap_start_locked(&s) == 0);
    CHECK(reg741 == 0x81 && s.ap_owned);
    CHECK(gm6_ap_restore_locked(&s) == 0);
    CHECK(reg741 == 0x80 && !s.ap_owned);
    CHECK(writes == 2 && last_write == 0x80);
    r = reads;
    w = writes;
    CHECK(gm6_ap_restore_locked(&s) == 0 && reads == r && writes == w);

    s = (struct gm6_state){ .ap_owned = true, .ap_original = 0x80 };
    reset_mock(0x83);
    CHECK(gm6_ap_restore_locked(&s) == -EIO);
    CHECK(reg741 == 0x83 && !s.ap_owned);
    CHECK(reads == 1 && writes == 0);

    s = (struct gm6_state){ .ap_owned = true, .ap_original = 0x80 };
    reset_mock(0x80);
    CHECK(gm6_ap_restore_locked(&s) == 0);
    CHECK(reg741 == 0x80 && !s.ap_owned);
    CHECK(reads == 1 && writes == 0);

    s = (struct gm6_state){0};
    reset_mock(0x83);
    CHECK(gm6_ap_restore_locked(&s) == 0);
    CHECK(reg741 == 0x83 && !s.ap_owned);
    CHECK(reads == 0 && writes == 0);
}

static void test_restore_confirmed_external_bit2_changes(void)
{
    struct gm6_state s = {0};

    /* Confirmed acquisition from 0x04: external 5 -> 1 clears bit2. */
    reset_mock(0x04);
    CHECK(gm6_ap_start_locked(&s) == 0);
    CHECK(reg741 == 0x05);
    reg741 = 0x01;
    reads = writes = 0;
    last_write = -1;
    CHECK(gm6_ap_restore_locked(&s) == 0);
    CHECK(reg741 == 0x00);
    CHECK(writes == 1 && last_write == 0x00);
    CHECK(!s.ap_owned);

    /* Reciprocal: confirmed 0 -> 1, then external 1 -> 5 changes bit2. */
    s = (struct gm6_state){0};
    reset_mock(0x00);
    CHECK(gm6_ap_start_locked(&s) == 0);
    CHECK(reg741 == 0x01);
    reg741 = 0x05;
    reads = writes = 0;
    last_write = -1;
    CHECK(gm6_ap_restore_locked(&s) == 0);
    CHECK(reg741 == 0x04);
    CHECK(writes == 1 && last_write == 0x04);
    CHECK(!s.ap_owned);
}

static void test_restore_confirmed_bit0_already_cleared(void)
{
    struct gm6_state s = {0};

    reset_mock(0x00);
    CHECK(gm6_ap_start_locked(&s) == 0);
    CHECK(reg741 == 0x01);
    reg741 = 0x04; /* EC already cleared bit0 and changed bit2. */
    reads = writes = 0;
    last_write = -1;
    CHECK(gm6_ap_restore_locked(&s) == 0);
    CHECK(reg741 == 0x04);
    CHECK(writes == 0);
    CHECK(!s.ap_owned);
}

static void test_restore_confirmed_1_to_3_rejected_without_write(void)
{
    struct gm6_state s = {0};

    /* Confirmed start from 0x04, then externally observed as 0x01. */
    reset_mock(0x04);
    CHECK(gm6_ap_start_locked(&s) == 0);
    CHECK(reg741 == 0x05 && s.ap_owned && s.ap_confirmed);
    reg741 = 0x01;
    reads = writes = 0;
    last_write = -1;
    /* First ECRR/WMI pair reads 0x01; hook changes to 0x03 before
       the second pair so both ECRR and WMI read 0x03. */
    ecrr_hook_reads = 1;
    ecrr_hook_value = 0x03;
    CHECK(gm6_ap_restore_locked(&s) == -EIO);
    CHECK(reg741 == 0x03);
    CHECK(writes == 0);
    CHECK(reads == 2);
    CHECK(ecrr_hook_reads == 0);
}

static void test_restore_confirmed_rejects_unexpected_changes(void)
{
    struct gm6_state s = {0};

    /* Unknown changed bit (bit1) while bit0 is still set. */
    reset_mock(0x00);
    CHECK(gm6_ap_start_locked(&s) == 0);
    reg741 = 0x03;
    reads = writes = 0;
    last_write = -1;
    CHECK(gm6_ap_restore_locked(&s) == -EIO);
    CHECK(reg741 == 0x03);
    CHECK(writes == 0);

    /* Changed bit7 while bit0 is still set. */
    s = (struct gm6_state){0};
    reset_mock(0x00);
    CHECK(gm6_ap_start_locked(&s) == 0);
    reg741 = 0x81;
    reads = writes = 0;
    last_write = -1;
    CHECK(gm6_ap_restore_locked(&s) == -EIO);
    CHECK(reg741 == 0x81);
    CHECK(writes == 0);

    /* Mismatched WMI and ECRR reads. */
    s = (struct gm6_state){0};
    reset_mock(0x00);
    CHECK(gm6_ap_start_locked(&s) == 0);
    reg741 = 0x01;
    read_override = 0x05;
    reads = writes = 0;
    last_write = -1;
    CHECK(gm6_ap_restore_locked(&s) == -EIO);
    CHECK(reg741 == 0x01);
    CHECK(writes == 0);
}

int main(void)
{
    test_enable_preserves_bit7();
    test_enable_4_to_5_and_restore();
    test_idempotent_preenabled();
    test_exhaustive_inputs();
    test_invalid_values();
    test_read_mismatch_and_fe();
    test_write_error_after_apply();
    test_restore_ownership_and_no_clobber();
    test_restore_confirmed_external_bit2_changes();
    test_restore_confirmed_bit0_already_cleared();
    test_restore_confirmed_1_to_3_rejected_without_write();
    test_restore_confirmed_rejects_unexpected_changes();
    puts("test_ap: OK");
    return 0;
}
'''

with tempfile.TemporaryDirectory() as tmp:
    tmp = Path(tmp)
    c_file = tmp / "test_ap.c"
    exe = tmp / "test_ap"
    c_file.write_text(PREFIX + "\n" + extracted + "\n" + SUFFIX)
    subprocess.run(
        ["cc", "-std=gnu11", "-Wall", "-Wextra", "-Werror", "-O2",
         str(c_file), "-o", str(exe)],
        check=True,
    )
    subprocess.run([str(exe)], check=True)

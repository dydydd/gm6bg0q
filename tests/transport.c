#include <assert.h>
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

extern int gm6_qualify(void);
extern int gm6_read(int index);
extern int gm6_write(int index, uint32_t value);
extern int gm6_restore(const uint32_t *values, uint32_t valid, int adapter);
extern int gm6_manual(uint32_t value);
extern int gm6_manual_active(void);
extern int gm6_limits_active(void);
extern uint16_t gm6_key_step(uint8_t pos, uint8_t data, uint8_t aux);

static uint8_t regs[65536];
static int writes, fault, cutoff = 4;

void gm6_fan_fault(uint16_t address, int expected, int actual)
{
	fprintf(stderr, "Unexpected fan fault at %x (%d, %d)\n", address, expected, actual);
	assert(0);
}

int gm6_ecrr(uint16_t address)
{
	return address == 0x43e ? 49 : regs[address];
}

int gm6_wmi(const uint8_t *request, uint8_t *reply)
{
	uint16_t addr = request[0] | ((uint16_t)request[1] << 8);

	assert(!request[3] && !request[4] && !request[6] && !request[7]);
	if (fault) {
		memset(reply, 0xfe, 4);
		return 4;
	}
	if (request[5] == 0) {
		assert(addr == 0x751);
		writes++;
		regs[addr] = request[2];
	} else {
		assert(request[5] == 1 && !request[2]);
	}
	reply[0] = regs[addr];
	return cutoff;
}

int main(void)
{
	regs[0x740] = 16;
	regs[0x78e] = 0x6c;
	regs[0x751] = 0x51;
	assert(gm6_qualify() == 0);
	assert(gm6_read(0) == 2 && gm6_read(1) == 1);
	assert(gm6_read(13) == 49000 && writes == 0);
	assert(gm6_write(0, 0) == 0 && regs[0x751] == 0xe1);
	assert(gm6_write(1, 0) == 0 && regs[0x751] == 0xa1);
	assert(gm6_write(0, 0x100) == -EINVAL && writes == 2);
	uint32_t prefs[6] = { 0 };
	int saved_writes = writes;
	assert(gm6_restore(NULL, 0x3c, 0) == -EINVAL);
	assert(gm6_restore(prefs, 0, 0) == 0);
	assert(gm6_restore(prefs, 0x3, 1) == 0);
	assert(writes == saved_writes);
	assert(gm6_manual_active() == 0);
	assert(gm6_limits_active() == 0);
	assert(gm6_write(21, UINT32_MAX) == -EINVAL);
	assert(gm6_key_step(0, 0xe0, 0) == 0x100);
	assert(gm6_key_step(3, 0x76, 0) == 0x401);
	assert(gm6_key_step(3, 0x76, 0x20) == 0x300);
	assert(gm6_key_step(7, 0xdb, 0) == 2);
	for (int len = -1; len <= 41; len++) {
		cutoff = len;
		int value = gm6_read(7);
		assert(len < 4 || len > 40 ? value < 0 : value == 0xa1);
	}
	fault = 1;
	assert(gm6_qualify() == -EIO);
	assert(gm6_write(1, 1) == -EIO && writes == 2);
	puts("GM6 Rust/C transport simulation passed");
	return 0;
}

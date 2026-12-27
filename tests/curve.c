#include <assert.h>
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>

typedef uint16_t u16;
typedef uint32_t u32;
struct pid { int refs; };
struct work_struct { int unused; };
struct gm6_state {
	struct work_struct manual_work;
	struct pid *curve_owner;
	unsigned long manual_deadline;
	unsigned int curve_timeout_ms;
	u16 curve_request, curve_pending;
	unsigned long confirm_deadline;
};
static struct pid owner, other, *current = &owner;
static struct gm6_state state;
static unsigned long jiffies, delay_requested;
static bool gm6_suspended, fail_disable;
static uint8_t regs[65536];
static int writes, sensor_error;
static bool timed, lagging;
static int fault_addr, fault_expected, fault_actual;

void gm6_fan_fault(u16 addr, int expected, int actual)
{
    fault_addr = addr;
    fault_expected = expected;
    fault_actual = actual;
}

extern int gm6_manual(u32 value);
extern int gm6_read(int index);
extern int gm6_manual_active(void);
extern int gm6_limits_active(void);
extern int gm6_curve(int start, u16 target);

#define BIT(n) (1u << (n))
#define HZ 1000ul
#define jiffies_to_msecs(x) ((unsigned int)(x))
#define dev_info(...) ((void)0)
#define guard(kind) (void)
#define gm6_lock state
#define task_tgid(p) (p)
#define get_pid(p) ((p)->refs++, (p))
#define put_pid(p) ((p)->refs--)
#define time_before(a,b) ((long)((a)-(b)) < 0)
#define time_after_eq(a,b) (!time_before(a,b))
#define min_t(t,a,b) ((a) < (b) ? (a) : (b))
#define to_delayed_work(p) (p)
#define container_of(p,t,m) ((t *)(p))
#define dev_err_ratelimited(dev, ...) do { if (0) printf(__VA_ARGS__); } while (0)
#define mod_delayed_work(q,w,d) (delay_requested = (d))

int gm6_ecrr(u16 addr)
{
	if (timed) jiffies += 12;
	return sensor_error ? -EIO : regs[addr];
}

int gm6_wmi(const uint8_t *packet, uint8_t *reply)
{
	u16 addr = packet[0] | (packet[1] << 8);
	if (timed) jiffies += packet[5] ? 56 : 67;
	if (!packet[5]) {
		assert(addr == 0x7c5 || addr == 0x7c6 || addr == 0x1804 ||
		       addr == 0x1809 || (addr >= 0xf00 && addr < 0xf60));
		if (addr == 0x7c6 && !packet[2] && fail_disable)
			return -EIO;
		regs[addr] = packet[2];
		if (addr == 0x1804 || addr == 0x1809) {
			if (lagging)
				regs[addr] = 149;
			else
				regs[addr == 0x1804 ? 0x461 : 0x469] = packet[2];
		}
		writes++;
	}
	reply[0] = regs[addr];
	return 4;
}

/* DRIVER */

static void start(void)
{
	regs[0x740] = 16;
	regs[0x78e] = 0x40;
	regs[0x43e] = 70;
	regs[0x44f] = 35;
	regs[0x464] = regs[0x46c] = 12;
	regs[0x1804] = regs[0x461] = 100;
	regs[0x1809] = regs[0x469] = 80;
	assert(!gm6_curve_locked(&state, 0x19696));
	assert(state.manual_deadline == jiffies + 3 * HZ);
	assert(gm6_manual_active() && owner.refs == 1);
	assert(gm6_read(22) == 0x8004);
	assert(delay_requested == HZ && state.curve_timeout_ms == 0);
}

static void released(void)
{
	assert(!gm6_manual_active() && !owner.refs && !other.refs);
	assert(!state.curve_request && !state.curve_pending);
	assert(!regs[0x7c5] && !regs[0x7c6]);
	assert(gm6_read(22) == 0);
	for (int i = 0xf00; i < 0xf60; i++)
		assert(!regs[i]);
	assert(gm6_curve_locked(&state, 0x9696) == -ESTALE);
}

/* Replay the request and PWM samples from the successful GM6BG0Q smoke
 * run. Emulate the EC between observations, not the Linux guard. */
static void smoke_trace(void)
{
	lagging = true;
	start();
	int staged = writes;
	unsigned long confirmation = state.confirm_deadline;
	jiffies += 100;
	regs[0x461] = 200;
	regs[0x1804] = 152;
	regs[0x469] = regs[0x1809] = 150;
	gm6_manual_work(&state.manual_work);
	assert(state.curve_pending == 0xff00 && state.confirm_deadline == confirmation);
	assert(gm6_manual_active() && writes == staged);

	jiffies += 1500;
	regs[0x461] = regs[0x1804] = 150;
	assert(!gm6_curve_locked(&state, 0x9696));
	assert(!state.curve_pending && writes == staged);
	jiffies += 1500;
	assert(!gm6_curve_locked(&state, 0x9696));
	assert(writes == staged);

	lagging = false;
	assert(!gm6_curve_locked(&state, 0xb496));
	assert(gm6_read(23) == 0xb496 && writes == staged + 2);
	assert(regs[0xf20] == 180 && regs[0xf50] == 150);
	jiffies += 2000;
	assert(!gm6_curve_locked(&state, 0xb4b4));
	assert(gm6_read(23) == 0xb4b4 && writes == staged + 4);
	assert(regs[0xf20] == 180 && regs[0xf50] == 180);
	jiffies += 3044;
	gm6_manual_work(&state.manual_work);
	assert(state.curve_timeout_ms == 3044);
	released();

	/* One unit past the observed upper bound must fail immediately,
	 * even during initial confirmation. */
	lagging = true;
	start();
	regs[0x461] = 201;
	gm6_manual_work(&state.manual_work);
	released();
	lagging = false;
}

static void request_confirmation(void)
{
	/* Replay the 2026-12-27 trace: both PWM windows 149, then CPU 144,
	 * while ECRR still shows 100/80. Neither is a confirmed 150/150. */
	lagging = true;
	start();
	int staged = writes;
	assert(regs[0x1804] == 149 && regs[0x1809] == 149);
	assert(gm6_read(23) == 0x6450 && state.curve_pending == 0xffff);
	regs[0x1804] = 144;
	jiffies += HZ;
	assert(!gm6_curve_locked(&state, 0x9696));
	assert(writes == staged && state.curve_pending == 0xffff);
	regs[0x461] = 150;
	gm6_manual_work(&state.manual_work);
	assert(state.curve_pending == 0xff);
	regs[0x469] = 150;
	jiffies += HZ;
	assert(!gm6_curve_locked(&state, 0x9696));
	assert(!state.curve_pending && writes == staged);
	assert(!gm6_curve_locked(&state, 0xb496));
	assert(state.curve_pending == 0xff00 && writes == staged + 2);
	regs[0x469] = 149;
	gm6_manual_work(&state.manual_work);
	released();

	start();
	assert(gm6_curve_locked(&state, 0xb496) == -EAGAIN);
	released();
	start();
	assert(gm6_curve_locked(&state, 0) == -ENODATA);
	released();

	jiffies = (unsigned long)-2500;
	start();
	staged = writes;
	for (int i = 1; i < 10; ++i) {
		jiffies += HZ;
		assert(!gm6_curve_locked(&state, 0x9696));
		assert(writes == staged);
	}
	jiffies += HZ;
	gm6_manual_work(&state.manual_work);
	assert(!state.curve_timeout_ms);
	released();

	start();
	regs[0x469] = 0;
	gm6_manual_work(&state.manual_work);
	released();

	lagging = false;
	start();
	assert(!state.curve_pending);
	regs[0x461] = 100;
	assert(gm6_curve_locked(&state, 0x9696) == -EIO);
	released();
	regs[0x461] = 180;
	staged = writes;
	assert(gm6_curve_locked(&state, 0x19696) == -EBUSY && writes == staged);
	released();
}

int main(void)
{
	assert(gm6_curve_locked(&state, 0x10000) == -EINVAL);
	assert(gm6_curve_locked(&state, 0x29696) == -EINVAL);
	gm6_suspended = true;
	assert(gm6_curve_locked(&state, 0x19696) == -EIO && !writes);
	gm6_suspended = false;
	start();
	int baseline = writes;
	current = &other;
	assert(gm6_curve_locked(&state, 0x9696) == -ESTALE);
	assert(gm6_curve_locked(&state, 0) == -ESTALE);
	assert(gm6_curve_locked(&state, 0x19696) == -EBUSY);
	current = &owner;
	jiffies += HZ;
	delay_requested = 0;
	assert(!gm6_curve_locked(&state, 0x96c8));
	assert(writes == baseline + 2 && !delay_requested);
	assert(regs[0xf50] == 200 && regs[0x1809] == 200);
	gm6_manual_work(&state.manual_work);
	assert(delay_requested == HZ && writes == baseline + 2);
	assert(!gm6_curve_locked(&state, 0));
	released();

	jiffies = (unsigned long)-150;
	start();
	jiffies += 3 * HZ - 1;
	gm6_manual_work(&state.manual_work);
	assert(delay_requested == 1 && gm6_manual_active());
	jiffies++;
	assert(gm6_curve_locked(&state, 0xc8c8) == -ETIMEDOUT);
	released();
	for (int fault = 0; fault < 7; fault++) {
		start();
		switch (fault) {
		case 0: jiffies += 3 * HZ; break;
		case 1: regs[0x43e] = 87; break;
		case 2: regs[0x44f] = 70; break;
		case 3: regs[0x46c] = 0; break;
		case 4: sensor_error = 1; assert(gm6_read(22) == -EIO); break;
		case 5: regs[0x1804] = 0; break;
		case 6: regs[0x43e] = 255; break;
		}
		gm6_manual_work(&state.manual_work);
		assert(state.curve_timeout_ms == (fault ? 0u : 3000u));
		sensor_error = 0;
		released();
	}
	assert(fault_addr == 0x1804 && fault_expected == 150 && fault_actual == 0);
	request_confirmation();
	smoke_trace();
	timed = true;
	unsigned long before = jiffies;
	start();
	assert(jiffies - before > 25 * HZ);
	jiffies += 1200;
	gm6_manual_work(&state.manual_work);
	assert(!gm6_curve_locked(&state, 0xb4b4));
	jiffies += 3000;
	before = jiffies;
	gm6_manual_work(&state.manual_work);
	assert(state.curve_timeout_ms == 3000);
	assert(jiffies - before > 20 * HZ);
	released();

	start();
	jiffies += 2900;
	assert(gm6_curve_locked(&state, 0x9696) == -ETIMEDOUT);
	released();
	assert(!state.curve_timeout_ms);
	timed = false;
	start();
	fail_disable = true;
	assert(gm6_release_manual_locked(&state) < 0 && gm6_manual_active());
	assert(gm6_curve_locked(&state, 0xc8c8) == -ESTALE);
	gm6_manual_work(&state.manual_work);
	assert(gm6_manual_active() && delay_requested == HZ);
	fail_disable = false;
	jiffies += HZ;
	gm6_manual_work(&state.manual_work);
	released();
	start();
	regs[0x43e] = 87;
	assert(gm6_curve_locked(&state, 0xc8c8) == -ERANGE);
	released();
	puts("GM6 curve watchdog, ownership and recovery passed");
	return 0;
}

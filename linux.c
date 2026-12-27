#include <linux/acpi.h>
#include <linux/capability.h>
#include <linux/delay.h>
#include <linux/dmi.h>
#include <linux/hwmon.h>
#include <linux/hwmon-sysfs.h>
#include <linux/i8042.h>
#include <linux/input.h>
#include <linux/jiffies.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/sched/signal.h>
#include <linux/wmi.h>
#include <linux/workqueue.h>

#define GM6_MGMT "ABBC0F6F-8EA1-11D1-00A0-C90629100000"
#define GM6_EVENTS "ABBC0F72-8EA1-11D1-00A0-C90629100000"

static bool enable_writes;
module_param(enable_writes, bool, 0400);
MODULE_PARM_DESC(enable_writes, "Allow explicit requests after identity checks (default off)");
static bool enable_f21;
module_param(enable_f21, bool, 0400);
MODULE_PARM_DESC(enable_f21, "Translate the touchpad shortcut into F21 (default off)");
static bool enable_manual;
module_param(enable_manual, bool, 0400);
MODULE_PARM_DESC(enable_manual, "Allow timed manual fan control (default off)");
static bool enable_curve;
module_param(enable_curve, bool, 0400);
MODULE_PARM_DESC(enable_curve, "Allow guarded live fan curves (default off)");
static bool enable_limits;
module_param(enable_limits, bool, 0400);
MODULE_PARM_DESC(enable_limits, "Allow TDP limit writes (default off)");
static bool enable_hotkeys;
module_param(enable_hotkeys, bool, 0400);
MODULE_PARM_DESC(enable_hotkeys, "Enable AP hotkey gate on the matching platform (default off)");

static DEFINE_MUTEX(gm6_lock);
static bool gm6_suspended;

struct gm6_state {
	struct device *dev;
	struct input_dev *input;
	atomic_t presses;
	bool ap_owned;
	bool ap_confirmed;
	u8 ap_original;
	struct delayed_work touchpad;
	u8 pos;
	struct delayed_work ac_work;
	struct delayed_work manual_work;
	unsigned long manual_deadline;
	struct pid *curve_owner;
	unsigned int curve_timeout_ms;
	u16 curve_request;
	u16 curve_pending;
	unsigned long confirm_deadline;
	u32 values[6];
	u32 valid;
};

int gm6_ecrr(u16 address);
void gm6_fan_fault(u16 address, int expected, int actual);
int gm6_wmi(const u8 *request, u8 *reply);
extern int gm6_qualify(void);
extern int gm6_read(int index);
extern int gm6_write(int index, u32 value);
extern int gm6_restore(const u32 *values, u32 valid, int adapter);
extern int gm6_manual(u32 value);
extern int gm6_curve(int start, u16 target);
extern int gm6_manual_active(void);
extern int gm6_limits_active(void);
extern u16 gm6_key_step(u8 pos, u8 data, u8 aux);

int gm6_ecrr(u16 address)
{
	union acpi_object arg = { .type = ACPI_TYPE_INTEGER };
	struct acpi_object_list args = { .count = 1, .pointer = &arg };
	unsigned long long value;
	acpi_status status;

	lockdep_assert_held(&gm6_lock);
	if (gm6_suspended)
		return -EIO;
	arg.integer.value = address;
	status = acpi_evaluate_integer(NULL, "\\_SB.INOU.ECRR", &args, &value);
	usleep_range(6000, 12000);
	if (ACPI_FAILURE(status)) {
		pr_err_ratelimited("gm6bg0q: ECRR 0x%04x failed (ACPI %u)\n", address, status);
		return -EIO;
	}
	if (value > U8_MAX)
		return -ERANGE;
	return value;
}

int gm6_wmi(const u8 *request, u8 *reply)
{
	struct acpi_buffer in = { 8, (void *)request };
	struct acpi_buffer out = { ACPI_ALLOCATE_BUFFER, NULL };
	union acpi_object *obj;
	acpi_status status;
	int result = -EIO;

	lockdep_assert_held(&gm6_lock);
	if (gm6_suspended)
		return -EIO;
	if (!enable_writes && request[5] != 1)
		return -EROFS;
	status = wmi_evaluate_method(GM6_MGMT, 0, 4, &in, &out);
	obj = out.pointer;
	if (ACPI_SUCCESS(status) && obj && obj->type == ACPI_TYPE_BUFFER &&
	    obj->buffer.pointer && obj->buffer.length >= 4 && obj->buffer.length <= 40) {
		result = obj->buffer.length;
		memcpy(reply, obj->buffer.pointer, result);
	}
	kfree(out.pointer);
	return result;
}

/* Negative actual means transport failure. Never issue a retry write. */
void gm6_fan_fault(u16 address, int expected, int actual)
{
	lockdep_assert_held(&gm6_lock);
	if (actual < 0) {
		pr_err_ratelimited("gm6bg0q: fan %s 0x%04x value=%d error=%d\n",
				   expected < 0 ? "read" : "write", address, expected, actual);
	} else if (address == 0x1804 || address == 0x1809) {
		int request = gm6_ecrr(address == 0x1804 ? 0x461 : 0x469);

		pr_warn_ratelimited("gm6bg0q: fan 0x%04x expected=%d actual=%d ECRR request=%d\n",
				   address, expected, actual, request);
	} else {
		pr_err_ratelimited("gm6bg0q: fan 0x%04x expected=%d actual=%d\n",
				   address, expected, actual);
	}
}

static int gm6_ap_wmi_read_locked(void)
{
	const u8 request[8] = { 0x41, 0x07, 0, 0, 0, 1, 0, 0 };
	u8 reply[40];
	int size;

	size = gm6_wmi(request, reply);
	if (size < 0)
		return size;
	if (size < 4 || size > 40)
		return -EIO;
	if (reply[0] == 0xfe && reply[1] == 0xfe &&
	    reply[2] == 0xfe && reply[3] == 0xfe)
		return -EIO;
	return reply[0];
}

static int gm6_ap_wmi_write_locked(u8 value)
{
	const u8 request[8] = { 0x41, 0x07, value, 0, 0, 0, 0, 0 };
	u8 reply[40];
	int size;

	size = gm6_wmi(request, reply);
	if (size < 0)
		return size;
	if (size < 4 || size > 40)
		return -EIO;
	if (reply[0] == 0xfe && reply[1] == 0xfe &&
	    reply[2] == 0xfe && reply[3] == 0xfe)
		return -EIO;
	return 0;
}

static int gm6_ap_restore_locked(struct gm6_state *state)
{
	u8 original, target;
	int ecrr, wmi, result;

	if (!state->ap_owned)
		return 0;
	original = state->ap_original;
	target = original | 1;
	ecrr = gm6_ecrr(0x741);
	wmi = gm6_ap_wmi_read_locked();
	if (ecrr < 0 || wmi < 0) {
		dev_err(state->dev, "AP hotkey: failed to verify 0x741 before restore (ecrr=%d wmi=%d)\n",
			ecrr, wmi);
		return ecrr < 0 ? ecrr : wmi;
	}
	if (ecrr != wmi) {
		dev_err(state->dev, "AP hotkey: 0x741 read mismatch before restore (ecrr=0x%02x wmi=0x%02x)\n",
			ecrr, wmi);
		return -EIO;
	}
	if (state->ap_confirmed && (original == 0x04 || original == 0x00) &&
	    (((ecrr ^ target) & ~0x01u) == 0x04u)) {
		int first = ecrr;

		ecrr = gm6_ecrr(0x741);
		wmi = gm6_ap_wmi_read_locked();
		if (ecrr < 0 || wmi < 0) {
			dev_err(state->dev, "AP hotkey: failed to recheck 0x741 before restore (ecrr=%d wmi=%d)\n",
				ecrr, wmi);
			return ecrr < 0 ? ecrr : wmi;
		}
		if (ecrr != first || wmi != first) {
			dev_err(state->dev, "AP hotkey: repeated 0x741 read mismatch before restore (first=0x%02x ecrr=0x%02x wmi=0x%02x)\n",
				first, ecrr, wmi);
			return -EIO;
		}
		original = first & ~0x01u;
		target = original | 1;
	}
	if (ecrr == original) {
		state->ap_owned = false;
		state->ap_confirmed = false;
		return 0;
	}
	if (ecrr != target) {
		dev_err(state->dev, "AP hotkey: 0x741 changed to 0x%02x, leaving untouched\n",
			ecrr);
		state->ap_owned = false;
		state->ap_confirmed = false;
		return -EIO;
	}
	result = gm6_ap_wmi_write_locked(original);
	if (result)
		dev_err(state->dev, "AP hotkey: failed to restore 0x741: %d\n", result);
	ecrr = gm6_ecrr(0x741);
	wmi = gm6_ap_wmi_read_locked();
	if (ecrr != original || wmi != original) {
		dev_err(state->dev, "AP hotkey: restore readback failed (ecrr=%d wmi=%d expected=0x%02x)\n",
			ecrr, wmi, original);
		if (result)
			return result;
		return -EIO;
	}
	state->ap_owned = false;
	state->ap_confirmed = false;
	return 0;
}

static int gm6_ap_start_locked(struct gm6_state *state)
{
	u8 original, target;
	int ecrr, wmi, result;

	result = gm6_qualify();
	if (result)
		return result;
	ecrr = gm6_ecrr(0x741);
	if (ecrr < 0)
		return ecrr;
	wmi = gm6_ap_wmi_read_locked();
	if (wmi < 0)
		return wmi;
	if (ecrr != wmi) {
		dev_err(state->dev, "AP hotkey: 0x741 read mismatch (ecrr=0x%02x wmi=0x%02x)\n",
			ecrr, wmi);
		return -EIO;
	}
	if (enable_curve)
		dev_info(state->dev, "curve AP before hotkey setup: 0x%02x\n", ecrr);
	if (ecrr == 1 || ecrr == 0x81 || ecrr == 0x05)
		return 0;
	if (ecrr != 0 && ecrr != 0x80 && ecrr != 0x04) {
		dev_err(state->dev, "AP hotkey: unexpected 0x741 value 0x%02x\n", ecrr);
		return -EINVAL;
	}
	original = ecrr;
	target = original | 1;
	state->ap_original = original;
	state->ap_owned = true;
	state->ap_confirmed = false;
	result = gm6_ap_wmi_write_locked(target);
	if (result) {
		dev_err(state->dev, "AP hotkey: failed to set 0x741 bit0: %d\n", result);
		(void)gm6_ap_restore_locked(state);
		return result;
	}
	ecrr = gm6_ecrr(0x741);
	wmi = gm6_ap_wmi_read_locked();
	if (ecrr != target || wmi != target) {
		dev_err(state->dev, "AP hotkey: readback mismatch (ecrr=%d wmi=%d expected=0x%02x)\n",
			ecrr, wmi, target);
		(void)gm6_ap_restore_locked(state);
		if (ecrr < 0)
			return ecrr;
		if (wmi < 0)
			return wmi;
		return -EIO;
	}
	state->ap_confirmed = true;
	return 0;
}

static int gm6_ap_start(struct gm6_state *state)
{
	guard(mutex)(&gm6_lock);
	return gm6_ap_start_locked(state);
}

static int read_value(int index)
{
	guard(mutex)(&gm6_lock);
	return gm6_read(index);
}

static ssize_t value_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	int value = read_value(to_sensor_dev_attr(attr)->index);

	if (value < 0)
		return value;
	return sysfs_emit(buf, "%d\n", value);
}

static ssize_t value_store(struct device *dev, struct device_attribute *attr,
			   const char *buf, size_t count)
{
	struct gm6_state *state = dev_get_drvdata(dev);
	int index = to_sensor_dev_attr(attr)->index;
	u32 value;
	int active, result;

	if (!enable_writes)
		return -EROFS;
	if (!capable(CAP_SYS_ADMIN))
		return -EPERM;
	if (memchr(buf, 0, count) || kstrtou32(buf, 10, &value))
		return -EINVAL;
	guard(mutex)(&gm6_lock);
	if (gm6_suspended)
		return -EIO;
	active = gm6_manual_active();
	if (active < 0)
		return active;
	if (active > 0)
		return -EBUSY;
	result = gm6_write(index, value);
	if (result)
		return result;
	if (index >= 2 && index <= 5) {
		state->values[index] = value;
		state->valid |= BIT(index);
	}
	return count;
}

/* Invalidate before attempting cleanup. Even a failed suspend or cleanup
 * must never let the old writer renew a partially dismantled table. */
static void gm6_forget_curve(struct gm6_state *state)
{
	if (state->curve_owner) {
		put_pid(state->curve_owner);
		state->curve_owner = NULL;
		state->manual_deadline = jiffies;
	}
	state->curve_pending = 0;
	state->curve_request = 0;
}

static int gm6_stop_curve(struct gm6_state *state)
{
	int result;

	gm6_forget_curve(state);
	result = gm6_manual(0);
	if (result || gm6_manual_active()) {
		state->manual_deadline = jiffies;
		mod_delayed_work(system_wq, &state->manual_work, HZ);
		dev_err_ratelimited(state->dev, "curve cleanup incomplete (%d), retrying\n", result);
		return result ? result : -EIO;
	}
	return 0;
}

/* ECRR request bytes on this machine were checked after 9-10 seconds.
 * Keep both tachometers and temperatures guarded while awaiting an exact
 * match. Neither polling nor repeated writes of the same pair buy more time.
 * A previously confirmed channel must stay confirmed, even during a change
 * to the other fan. */
static int gm6_check_request(struct gm6_state *state, u16 target)
{
	u16 changed = target ^ state->curve_request;
	int actual = gm6_read(23);
	u16 diff, pending;

	if (actual < 0)
		return actual;
	if (changed) {
		state->curve_request = target;
		state->curve_pending = (changed & 0xff00 ? 0xff00 : 0) |
				       (changed & 0xff ? 0xff : 0);
		state->confirm_deadline = jiffies + 10 * HZ;
	}
	diff = actual ^ target;
	pending = (diff & 0xff00 ? 0xff00 : 0) | (diff & 0xff ? 0xff : 0);
	if ((actual >> 8) < 50 || (actual >> 8) > 200 ||
	    (actual & 0xff) < 50 || (actual & 0xff) > 200 ||
	    (pending & ~state->curve_pending) ||
	    (pending && time_after_eq(jiffies, state->confirm_deadline))) {
		dev_err_ratelimited(state->dev, "curve request mismatch: expected=%u/%u ECRR=%u/%u\n",
				    target >> 8, target & 0xff, actual >> 8, actual & 0xff);
		return -EIO;
	}
	state->curve_pending = pending;
	return 0;
}

/* Bit 16 starts a session. Unflagged pairs can only refresh the caller's
 * live session. A zero stops it. No refresh can stage a new table. */
static int gm6_curve_locked(struct gm6_state *state, u32 value)
{
	bool start = value & BIT(16);
	u16 target = value;
	int result;
	unsigned long entered, now;

	if (gm6_suspended)
		return -EIO;
	if (value > 0x1ffff || (start && !target))
		return -EINVAL;
	if (start) {
		if (state->curve_owner || gm6_manual_active() || gm6_limits_active())
			return -EBUSY;
	} else {
		if (!state->curve_owner || state->curve_owner != task_tgid(current))
			return -ESTALE;
		if (!target) {
			int check = gm6_check_request(state, state->curve_request);

			if (!check && state->curve_pending)
				check = -ENODATA;
			result = gm6_stop_curve(state);
			return result ? result : check;
		}
		if (time_after_eq(jiffies, state->manual_deadline)) {
			result = gm6_stop_curve(state);
			return result ? result : -ETIMEDOUT;
		}
	}
	entered = jiffies;
	result = 0;
	if (!start && target != state->curve_request) {
		result = gm6_check_request(state, state->curve_request);
		if (!result && state->curve_pending)
			result = -EAGAIN;
	}
	if (!result)
		result = gm6_curve(start, target);
	if (!result)
		result = gm6_check_request(state, target);
	now = jiffies;
	/* Staging and verifying the disabled table can take tens of seconds.
	 * A renewal, in contrast, must finish within the existing lease. */
	if (!result && !start && time_after_eq(now, state->manual_deadline))
		result = -ETIMEDOUT;
	if (result) {
		int cleanup;

		dev_err_ratelimited(state->dev, "curve %s failed (%d), elapsed %u ms\n",
				    start ? "start" : "refresh", result,
				    jiffies_to_msecs(now - entered));
		cleanup = gm6_stop_curve(state);
		return cleanup ? cleanup : result;
	}
	state->manual_deadline = now + 3 * HZ;
	if (start) {
		state->curve_timeout_ms = 0;
		state->curve_owner = get_pid(task_tgid(current));
		mod_delayed_work(system_wq, &state->manual_work, HZ);
	}
	return 0;
}

static ssize_t curve_target_store(struct device *dev, struct device_attribute *attr,
				  const char *buf, size_t count)
{
	u32 value;
	int result;

	if (!enable_curve || !enable_writes)
		return -EROFS;
	if (!capable(CAP_SYS_ADMIN))
		return -EPERM;
	if (memchr(buf, 0, count) || kstrtou32(buf, 10, &value))
		return -EINVAL;
	guard(mutex)(&gm6_lock);
	result = gm6_curve_locked(dev_get_drvdata(dev), value);
	if (result)
		return result;
	return count;
}
static DEVICE_ATTR_WO(curve_target);

/* Only a genuine missed heartbeat sets this. Cleanup may take much longer. */
static ssize_t curve_timeout_ms_show(struct device *dev, struct device_attribute *attr,
				     char *buf)
{
	struct gm6_state *state = dev_get_drvdata(dev);

	guard(mutex)(&gm6_lock);
	return sysfs_emit(buf, "%u\n", state->curve_timeout_ms);
}
static DEVICE_ATTR_RO(curve_timeout_ms);

static ssize_t manual_fan_store(struct device *dev, struct device_attribute *attr,
				const char *buf, size_t count)
{
	struct gm6_state *state = dev_get_drvdata(dev);
	u32 value;
	int active, limits, result;

	if (!enable_manual || !enable_writes)
		return -EROFS;
	if (!capable(CAP_SYS_ADMIN))
		return -EPERM;
	if (memchr(buf, 0, count) || kstrtou32(buf, 10, &value))
		return -EINVAL;
	guard(mutex)(&gm6_lock);
	if (gm6_suspended)
		return -EIO;
	active = gm6_manual_active();
	if (active < 0)
		return active;
	if (value != 0) {
		limits = gm6_limits_active();
		if (limits < 0)
			return limits;
		if (limits > 0 || active > 0)
			return -EBUSY;
	}
	if (!value)
		gm6_forget_curve(state);
	result = gm6_manual(value);
	if (result) {
		if (gm6_manual_active() > 0) {
			state->manual_deadline = jiffies;
			mod_delayed_work(system_wq, &state->manual_work, 0);
		}
		return result;
	}
	if (value != 0) {
		unsigned long timeout = msecs_to_jiffies(10000);

		state->manual_deadline = jiffies + timeout;
		mod_delayed_work(system_wq, &state->manual_work, timeout);
	}
	return count;
}

static ssize_t manual_fan_active_show(struct device *dev, struct device_attribute *attr,
				      char *buf)
{
	int value;

	guard(mutex)(&gm6_lock);
	value = gm6_manual_active();
	if (value < 0)
		return value;
	return sysfs_emit(buf, "%d\n", value);
}

/* Read the complete legacy table without changing the EC. This is kept as a
 * diagnostic surface until a matching two-pass hardware sample proves the
 * table layout safe to edit. */
static ssize_t fan_table_show(struct device *dev, struct device_attribute *attr,
				      char *buf)
{
	ssize_t written = 0;
	u16 address;

	guard(mutex)(&gm6_lock);
	if (gm6_manual_active())
		return -EBUSY;
	if (gm6_qualify())
		return -ENODEV;
	for (address = 0x0f00; address <= 0x0f5f; ++address) {
		int value = gm6_ecrr(address);
		if (value < 0)
			return value;
		written += sysfs_emit_at(buf, written, "%02x%s", value,
			address == 0x0f5f ? "\n" : " ");
	}
	return written;
}
static DEVICE_ATTR_RO(fan_table);

static ssize_t tdp_store(struct device *dev, struct device_attribute *attr,
			 const char *buf, size_t count)
{
	u32 value;
	int active, result;

	if (!enable_limits || !enable_writes)
		return -EROFS;
	if (!capable(CAP_SYS_ADMIN))
		return -EPERM;
	if (memchr(buf, 0, count) || kstrtou32(buf, 10, &value))
		return -EINVAL;
	guard(mutex)(&gm6_lock);
	if (gm6_suspended)
		return -EIO;
	active = gm6_manual_active();
	if (active < 0)
		return active;
	if (active > 0)
		return -EBUSY;
	result = gm6_write(21, value);
	if (result)
		return result;
	return count;
}

static SENSOR_DEVICE_ATTR_RW(profile, value, 0);
static SENSOR_DEVICE_ATTR_RW(boost, value, 1);
static SENSOR_DEVICE_ATTR_RW(charge, value, 2);
static SENSOR_DEVICE_ATTR_RW(fn_lock, value, 3);
static SENSOR_DEVICE_ATTR_RW(brightness, value, 4);
static SENSOR_DEVICE_ATTR_WO(rgb, value, 5);
static SENSOR_DEVICE_ATTR_WO(reset_tdp, value, 6);
static SENSOR_DEVICE_ATTR_RO(mode_byte, value, 7);
static SENSOR_DEVICE_ATTR_RO(pl1, value, 8);
static SENSOR_DEVICE_ATTR_RO(pl2, value, 9);
static SENSOR_DEVICE_ATTR_RO(pl4, value, 10);
static SENSOR_DEVICE_ATTR_RO(cpu_fan_raw, value, 11);
static SENSOR_DEVICE_ATTR_RO(gpu_fan_raw, value, 12);
static SENSOR_DEVICE_ATTR_RW(ac_auto_boot, value, 17);
static SENSOR_DEVICE_ATTR_RW(usb_powershare, value, 18);
static SENSOR_DEVICE_ATTR_WO(manual_fan, manual_fan, 19);
static SENSOR_DEVICE_ATTR_RO(manual_active, manual_fan_active, 20);
static SENSOR_DEVICE_ATTR_WO(tdp, tdp, 21);
static SENSOR_DEVICE_ATTR_RO(fan_control_raw, value, 22);
static SENSOR_DEVICE_ATTR_RO(fan_request_raw, value, 23);

static void gm6_touchpad(struct work_struct *work)
{
	struct gm6_state *state = container_of(to_delayed_work(work), struct gm6_state, touchpad);

	input_report_key(state->input, KEY_F21, 1);
	input_sync(state->input);
	input_report_key(state->input, KEY_F21, 0);
	input_sync(state->input);
}

static bool gm6_filter(unsigned char data, unsigned char str, struct serio *port, void *context)
{
	struct gm6_state *state = context;
	u16 step = gm6_key_step(state->pos, data, str & I8042_STR_AUXDATA);

	state->pos = step >> 8;
	if ((step & 0xff) == 2)
		schedule_delayed_work(&state->touchpad, msecs_to_jiffies(50));
	return (step & 0xff) == 1;
}

static void gm6_remove_filter(void *context)
{
	struct gm6_state *state = context;

	i8042_remove_filter(gm6_filter);
	cancel_delayed_work_sync(&state->touchpad);
}

static ssize_t mode_key_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	struct gm6_state *state = dev_get_drvdata(dev);

	return sysfs_emit(buf, "%u\n", (u32)atomic_read(&state->presses));
}
static DEVICE_ATTR_RO(mode_key);

static ssize_t ap_status_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	int value;

	guard(mutex)(&gm6_lock);
	value = gm6_ecrr(0x741);
	if (value < 0)
		return value;
	return sysfs_emit(buf, "%d\n", value);
}
static DEVICE_ATTR_RO(ap_status);

static struct attribute *gm6_attrs[] = {
	&sensor_dev_attr_profile.dev_attr.attr, &sensor_dev_attr_boost.dev_attr.attr,
	&sensor_dev_attr_charge.dev_attr.attr, &sensor_dev_attr_fn_lock.dev_attr.attr,
	&sensor_dev_attr_brightness.dev_attr.attr, &sensor_dev_attr_rgb.dev_attr.attr,
	&sensor_dev_attr_reset_tdp.dev_attr.attr, &sensor_dev_attr_mode_byte.dev_attr.attr,
	&sensor_dev_attr_pl1.dev_attr.attr, &sensor_dev_attr_pl2.dev_attr.attr,
	&sensor_dev_attr_pl4.dev_attr.attr, &sensor_dev_attr_cpu_fan_raw.dev_attr.attr,
	&sensor_dev_attr_gpu_fan_raw.dev_attr.attr, &dev_attr_mode_key.attr,
	&dev_attr_ap_status.attr,
	&sensor_dev_attr_ac_auto_boot.dev_attr.attr, &sensor_dev_attr_usb_powershare.dev_attr.attr,
	&sensor_dev_attr_manual_fan.dev_attr.attr,
	&sensor_dev_attr_manual_active.dev_attr.attr,
	&sensor_dev_attr_tdp.dev_attr.attr, &dev_attr_fan_table.attr,
	&sensor_dev_attr_fan_control_raw.dev_attr.attr, &dev_attr_curve_target.attr,
	&dev_attr_curve_timeout_ms.attr, &sensor_dev_attr_fan_request_raw.dev_attr.attr, NULL
};

static umode_t gm6_visible(struct kobject *obj, struct attribute *attr, int index)
{
	if (attr == &dev_attr_curve_target.attr || attr == &dev_attr_curve_timeout_ms.attr)
		return enable_writes && enable_curve ? attr->mode : 0;
	if (attr == &sensor_dev_attr_manual_fan.dev_attr.attr)
		return enable_writes && enable_manual ? attr->mode : 0;
	if (attr == &sensor_dev_attr_tdp.dev_attr.attr)
		return enable_writes && enable_limits ? attr->mode : 0;
	if (attr == &sensor_dev_attr_manual_active.dev_attr.attr)
		return attr->mode & 0444;
	return enable_writes ? attr->mode : (attr->mode & 0444);
}

static const struct attribute_group gm6_group = {
	.name = "gm6bg0q",
	.attrs = gm6_attrs,
	.is_visible = gm6_visible,
};

static umode_t sensor_visible(const void *data, enum hwmon_sensor_types type,
			      u32 attr, int channel)
{
	if (channel < 0 || channel > 1)
		return 0;
	if ((type == hwmon_temp && attr == hwmon_temp_input) ||
	    (type == hwmon_fan && attr == hwmon_fan_input))
		return 0444;
	return 0;
}

static int sensor_read(struct device *dev, enum hwmon_sensor_types type,
		       u32 attr, int channel, long *value)
{
	int result;

	if (!sensor_visible(NULL, type, attr, channel))
		return -EOPNOTSUPP;
	result = read_value((type == hwmon_temp ? 13 : 15) + channel);
	if (result < 0)
		return result;
	*value = result;
	return 0;
}

static const struct hwmon_ops sensor_ops = {
	.is_visible = sensor_visible, .read = sensor_read,
};

static const struct hwmon_channel_info * const sensor_info[] = {
	HWMON_CHANNEL_INFO(temp, HWMON_T_INPUT, HWMON_T_INPUT),
	HWMON_CHANNEL_INFO(fan, HWMON_F_INPUT, HWMON_F_INPUT),
	NULL
};

static const struct hwmon_chip_info chip = { .ops = &sensor_ops, .info = sensor_info };

static const struct {
	unsigned int event;
	unsigned int key;
} keys[] = {
	{ 0xb1, KEY_KBDILLUMDOWN }, { 0xb2, KEY_KBDILLUMUP },
	{ 0xb8, KEY_FN_ESC }, { 0xb9, KEY_KBDILLUMTOGGLE },
	{ 0xa4, KEY_RFKILL },
};

static int gm6_release_manual_locked(struct gm6_state *state)
{
	int attempt, active, result;

	gm6_forget_curve(state);
	active = gm6_manual_active();
	if (active < 0)
		return active;
	if (!active)
		return 0;
	for (attempt = 0; attempt < 3; attempt++) {
		result = gm6_manual(0);
		if (!result) {
			active = gm6_manual_active();
			if (active < 0)
				return active;
			if (!active)
				return 0;
			result = -EIO;
		}
	}
	return result;
}

static int gm6_release_limits_locked(void)
{
	int active = gm6_limits_active();

	if (active < 0)
		return active;
	if (!active)
		return 0;
	return gm6_write(21, 0);
}

static void gm6_ac_work(struct work_struct *work)
{
	struct gm6_state *state = container_of(to_delayed_work(work), struct gm6_state, ac_work);
	int active, result;

	guard(mutex)(&gm6_lock);
	if (gm6_suspended || !enable_writes)
		return;
	active = gm6_manual_active();
	if (active < 0) {
		dev_err_ratelimited(state->dev, "failed to read manual fan state: %d\n", active);
		return;
	}
	if (active > 0)
		return;
	result = gm6_qualify();
	if (result) {
		dev_err_ratelimited(state->dev, "qualification failed on AC event: %d\n", result);
		return;
	}
	result = gm6_restore(state->values, state->valid, 1);
	if (result)
		dev_err_ratelimited(state->dev, "failed to restore settings on AC event: %d\n", result);
}

static void gm6_manual_work(struct work_struct *work)
{
	struct gm6_state *state = container_of(to_delayed_work(work), struct gm6_state, manual_work);
	unsigned long delay, now;
	int active, result;

	guard(mutex)(&gm6_lock);
	if (gm6_suspended)
		return;
	active = gm6_manual_active();
	if (active <= 0) {
		if (active < 0)
			dev_err_ratelimited(state->dev, "failed to read manual fan state: %d\n", active);
		return;
	}
	now = jiffies;
	if (state->curve_owner) {
		result = 0;
		if (time_before(now, state->manual_deadline)) {
			result = gm6_curve(0, 0);
			if (!result)
				result = gm6_check_request(state, state->curve_request);
		}
		now = jiffies;
		if (result || time_after_eq(now, state->manual_deadline)) {
			if (result) {
				dev_err_ratelimited(state->dev, "curve guard stopped control: %d\n", result);
			} else {
				state->curve_timeout_ms = jiffies_to_msecs(now - (state->manual_deadline - 3 * HZ));
				dev_info(state->dev, "curve heartbeat expired after %u ms\n",
					 state->curve_timeout_ms);
			}
			gm6_stop_curve(state);
			return;
		}
		delay = min_t(unsigned long, HZ, state->manual_deadline - now);
	} else if (time_before(now, state->manual_deadline)) {
		delay = state->manual_deadline - now;
		if (!delay)
			delay = 1;
	} else {
		result = gm6_manual(0);
		active = gm6_manual_active();
		if (!result && active == 0)
			return;
		if (result)
			dev_err_ratelimited(state->dev, "failed to release manual fan control: %d\n", result);
		else if (active < 0)
			dev_err_ratelimited(state->dev, "failed to read manual fan state: %d\n", active);
		delay = HZ;
	}
	mod_delayed_work(system_wq, &state->manual_work, delay);
}

static void gm6_teardown(void *data)
{
	struct gm6_state *state = data;
	int result;

	{
		guard(mutex)(&gm6_lock);
		result = gm6_release_manual_locked(state);
		if (result)
			dev_err(state->dev, "failed to release manual fan control: %d\n", result);
		result = gm6_release_limits_locked();
		if (result)
			dev_err(state->dev, "failed to release TDP limits: %d\n", result);
		(void)gm6_ap_restore_locked(state);
		WRITE_ONCE(gm6_suspended, true);
	}
	cancel_delayed_work_sync(&state->ac_work);
	cancel_delayed_work_sync(&state->manual_work);
}

static int __maybe_unused gm6_suspend(struct device *dev)
{
	struct gm6_state *state = dev_get_drvdata(dev);
	int result;

	if (!state)
		return 0;
	{
		guard(mutex)(&gm6_lock);
		result = gm6_release_manual_locked(state);
		if (result) {
			state->manual_deadline = jiffies;
			mod_delayed_work(system_wq, &state->manual_work, HZ);
			dev_err(dev, "failed to release manual fan control: %d\n", result);
			return result;
		}
		result = gm6_release_limits_locked();
		if (result) {
			dev_err(dev, "failed to release TDP limits: %d\n", result);
			return result;
		}
		result = gm6_ap_restore_locked(state);
		if (result) {
			dev_err(dev, "failed to restore AP hotkey state: %d\n", result);
			return result;
		}
		WRITE_ONCE(gm6_suspended, true);
	}
	cancel_delayed_work_sync(&state->ac_work);
	cancel_delayed_work_sync(&state->manual_work);
	return 0;
}

static int __maybe_unused gm6_resume(struct device *dev)
{
	struct gm6_state *state = dev_get_drvdata(dev);
	int active = 0, result;

	if (!state)
		return 0;
	guard(mutex)(&gm6_lock);
	WRITE_ONCE(gm6_suspended, false);
	result = gm6_qualify();
	if (result) {
		WRITE_ONCE(gm6_suspended, true);
		return result;
	}
	if (enable_writes) {
		active = gm6_manual_active();
		if (active < 0) {
			WRITE_ONCE(gm6_suspended, true);
			return active;
		}
	}
	if (enable_hotkeys && !active) {
		result = gm6_ap_start_locked(state);
		if (result) {
			dev_err(dev, "failed to restore AP hotkey state on resume: %d\n", result);
			return result;
		}
	}
	if (enable_writes && !active) {
		result = gm6_restore(state->values, state->valid, 0);
		if (result) {
			dev_err(dev, "failed to restore settings on resume: %d\n", result);
			return result;
		}
	}
	return 0;
}

static void gm6_shutdown(struct wmi_device *wdev)
{
	struct device *dev = &wdev->dev;
	struct gm6_state *state = dev_get_drvdata(dev);
	int result;

	if (!state)
		return;
	{
		guard(mutex)(&gm6_lock);
		result = gm6_release_manual_locked(state);
		if (result)
			dev_err(dev, "failed to release manual fan control: %d\n", result);
		result = gm6_release_limits_locked();
		if (result)
			dev_err(dev, "failed to release TDP limits: %d\n", result);
		(void)gm6_ap_restore_locked(state);
		WRITE_ONCE(gm6_suspended, true);
	}
	cancel_delayed_work_sync(&state->ac_work);
	cancel_delayed_work_sync(&state->manual_work);
}

static const struct dev_pm_ops gm6_pm_ops = {
	SYSTEM_SLEEP_PM_OPS(gm6_suspend, gm6_resume)
};

static int gm6_probe(struct wmi_device *wdev, const void *context)
{
	struct device *dev = &wdev->dev;
	struct gm6_state *state;
	struct device *hwmon;
	int result, index;

	if (!dmi_match(DMI_SYS_VENDOR, "MECHREVO") ||
	    !dmi_match(DMI_BOARD_NAME, "GM6BG0Q") ||
	    !dmi_match(DMI_PRODUCT_NAME, "Jiaolong16K Series GM6BG0Q") ||
	    !dmi_match(DMI_BIOS_VERSION, "N.1.19MRO15") ||
	    !wmi_has_guid(GM6_MGMT))
		return -ENODEV;
	if (enable_hotkeys && !enable_writes)
		return -EINVAL;
	scoped_guard(mutex, &gm6_lock) {
		WRITE_ONCE(gm6_suspended, false);
		result = gm6_qualify();
	}
	if (result)
		return result;
	state = devm_kzalloc(dev, sizeof(*state), GFP_KERNEL);
	if (!state)
		return -ENOMEM;
	state->dev = dev;
	INIT_DELAYED_WORK(&state->ac_work, gm6_ac_work);
	INIT_DELAYED_WORK(&state->manual_work, gm6_manual_work);
	state->input = devm_input_allocate_device(dev);
	if (!state->input)
		return -ENOMEM;
	state->input->name = "GM6BG0Q hotkeys";
	state->input->id.bustype = BUS_HOST;
	if (enable_f21)
		input_set_capability(state->input, EV_KEY, KEY_F21);
	for (index = 0; index < ARRAY_SIZE(keys); index++)
		input_set_capability(state->input, EV_KEY, keys[index].key);
	result = input_register_device(state->input);
	if (result)
		return result;
	dev_set_drvdata(dev, state);
	result = devm_add_action_or_reset(dev, gm6_teardown, state);
	if (result)
		return result;
	hwmon = devm_hwmon_device_register_with_info(dev, "gm6bg0q", state, &chip, NULL);
	if (IS_ERR(hwmon))
		return PTR_ERR(hwmon);
	if (enable_f21) {
		INIT_DELAYED_WORK(&state->touchpad, gm6_touchpad);
		result = i8042_install_filter(gm6_filter, state);
		if (result)
			return result;
		result = devm_add_action_or_reset(dev, gm6_remove_filter, state);
		if (result)
			return result;
	}
	result = devm_device_add_group(dev, &gm6_group);
	if (result)
		return result;
	if (enable_hotkeys)
		return gm6_ap_start(state);
	return 0;
}

static void gm6_notify(struct wmi_device *wdev, union acpi_object *obj)
{
	struct gm6_state *state = dev_get_drvdata(&wdev->dev);
	int index;

	if (!obj || obj->type != ACPI_TYPE_INTEGER || !state)
		return;
	if (obj->integer.value == 0xb0) {
		atomic_inc(&state->presses);
		sysfs_notify(&wdev->dev.kobj, "gm6bg0q", "mode_key");
		return;
	}
	if (obj->integer.value == 0xab) {
		if (!READ_ONCE(gm6_suspended))
			queue_delayed_work(system_wq, &state->ac_work, 0);
		return;
	}
	for (index = 0; index < ARRAY_SIZE(keys); index++) {
		if (keys[index].event == obj->integer.value) {
			input_report_key(state->input, keys[index].key, 1);
			input_sync(state->input);
			input_report_key(state->input, keys[index].key, 0);
			input_sync(state->input);
			return;
		}
	}
}

static const struct wmi_device_id gm6_ids[] = {
	{ .guid_string = GM6_EVENTS }, {}
};

static struct wmi_driver gm6_driver = {
	.driver = {
		.name = "gm6bg0q",
		.pm = pm_sleep_ptr(&gm6_pm_ops),
	},
	.id_table = gm6_ids,
	.probe = gm6_probe,
	.notify = gm6_notify,
	.shutdown = gm6_shutdown,
};

module_wmi_driver(gm6_driver);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("MECHREVO GM6BG0Q Rust EC driver");

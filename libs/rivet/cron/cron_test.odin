package cron

import "core:log"
import "core:os"
import "core:testing"
import "core:time"
import "core:time/datetime"

@(private = "file")
utc_ms :: proc(year: i64, month, day, hour, minute: int) -> i64 {
	days := ordinal_of(year, month, day) - UNIX_EPOCH_ORDINAL
	return (days * 86_400 + i64(hour) * 3_600 + i64(minute) * 60) * 1000
}

@(private = "file")
next_utc :: proc(t: ^testing.T, text: string, after_ms: i64, loc := #caller_location) -> i64 {
	expression, parsed := parse(text)
	testing.expect(t, parsed, "parse failed", loc = loc)
	zone, loaded := load_zone("UTC")
	testing.expect(t, loaded, "UTC did not load", loc = loc)
	fire, ok := next_after(&expression, &zone, after_ms)
	testing.expect(t, ok, "no fire time", loc = loc)
	return fire
}

@(private = "file")
zone_or_skip :: proc(t: ^testing.T, name: string) -> (zone: Zone, ok: bool) {
	zone, ok = load_zone(name)
	if !ok {
		testing.expect(t, !os.exists("/usr/share/zoneinfo/America/New_York"), "zoneinfo present but zone failed to load")
		log.warnf("skipping %s: no zoneinfo on this machine", name)
	}
	return
}

@(test)
epoch_ordinal_matches_stdlib :: proc(t: ^testing.T) {
	testing.expect_value(t, UNIX_EPOCH_ORDINAL, datetime.unsafe_date_to_ordinal(datetime.Date{1970, 1, 1}))
	testing.expect_value(t, utc_ms(2026, 1, 1, 0, 0), i64(1_767_225_600_000))
}

@(test)
parses_steps_ranges_and_lists :: proc(t: ^testing.T) {
	every_five, ok := parse("*/5 * * * *")
	testing.expect(t, ok)
	testing.expect_value(t, every_five.minutes, bit_set[0 ..< 64;u64]{0, 5, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55})
	testing.expect(t, every_five.any_day && every_five.any_weekday)

	stepped, stepped_ok := parse("1-10/2 5/15 1,15,,20 */4 1-5")
	testing.expect(t, stepped_ok)
	testing.expect_value(t, stepped.minutes, bit_set[0 ..< 64;u64]{1, 3, 5, 7, 9})
	testing.expect_value(t, stepped.hours, bit_set[0 ..< 32;u32]{5, 20})
	testing.expect_value(t, stepped.days, bit_set[0 ..< 32;u32]{1, 15, 20})
	testing.expect_value(t, stepped.months, bit_set[0 ..< 16;u16]{1, 5, 9})
	testing.expect_value(t, stepped.weekdays, bit_set[0 ..< 8;u8]{1, 2, 3, 4, 5})
	testing.expect(t, !stepped.any_day && !stepped.any_weekday)

	padded, padded_ok := parse("  00  01 01,15 01    +5    ")
	testing.expect(t, padded_ok)
	testing.expect_value(t, padded.minutes, bit_set[0 ..< 64;u64]{0})
	testing.expect_value(t, padded.weekdays, bit_set[0 ..< 8;u8]{5})

	question, question_ok := parse("0 0 ? * ?")
	testing.expect(t, question_ok)
	testing.expect(t, question.any_day && question.any_weekday)
	testing.expect_value(t, question.days, bit_set[0 ..< 32;u32]{1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31})
}

@(test)
parses_names_and_sunday_aliases :: proc(t: ^testing.T) {
	named, ok := parse("0 0 * jan-MAR,Dec Mon-FRI")
	testing.expect(t, ok)
	testing.expect_value(t, named.months, bit_set[0 ..< 16;u16]{1, 2, 3, 12})
	testing.expect_value(t, named.weekdays, bit_set[0 ..< 8;u8]{1, 2, 3, 4, 5})

	weekend, weekend_ok := parse("0 0 * * SAT-SUN")
	testing.expect(t, weekend_ok)
	testing.expect_value(t, weekend.weekdays, bit_set[0 ..< 8;u8]{0, 6})

	seven, seven_ok := parse("0 0 * * 7")
	testing.expect(t, seven_ok)
	testing.expect_value(t, seven.weekdays, bit_set[0 ..< 8;u8]{0})

	every_day, every_day_ok := parse("0 0 * * 0-7")
	testing.expect(t, every_day_ok)
	testing.expect_value(t, every_day.weekdays, bit_set[0 ..< 8;u8]{0, 1, 2, 3, 4, 5, 6})
}

@(test)
parses_last_nearest_and_nth :: proc(t: ^testing.T) {
	last_day, ok := parse("0 0 L * *")
	testing.expect(t, ok)
	testing.expect(t, last_day.last_day)
	testing.expect_value(t, last_day.days, bit_set[0 ..< 32;u32]{})

	nearest, nearest_ok := parse("0 0 15W,1 * *")
	testing.expect(t, nearest_ok)
	testing.expect_value(t, nearest.nearest_weekdays, bit_set[0 ..< 32;u32]{15})
	testing.expect_value(t, nearest.days, bit_set[0 ..< 32;u32]{1})

	nth, nth_ok := parse("0 0 * * 1#2,5L,0#5")
	testing.expect(t, nth_ok)
	testing.expect_value(t, nth.nth_weekdays[1], bit_set[0 ..< 8;u8]{1})
	testing.expect_value(t, nth.nth_weekdays[4], bit_set[0 ..< 8;u8]{0})
	testing.expect_value(t, nth.last_weekdays, bit_set[0 ..< 8;u8]{5})
	testing.expect_value(t, nth.weekdays, bit_set[0 ..< 8;u8]{})
}

@(test)
rejects_invalid_expressions :: proc(t: ^testing.T) {
	invalid := []string {
		"",
		"   ",
		"* * * *",
		"* * * * * *",
		"0 * * * * * *",
		"@daily",
		"@hourly",
		"60 * * * *",
		"* 24 * * *",
		"* * 0 * *",
		"* * 32 * *",
		"* * * 0 *",
		"* * * 13 *",
		"* * * * 8",
		"* * * * foo",
		"* * * xyz *",
		"* * * * monday",
		"*/0 * * * *",
		"5-1 * * * *",
		"1- * * * *",
		"-1 * * * *",
		"*,5 * * * *",
		"1-2-3 * * * *",
		"1/2/3 * * * *",
		"* * 5L * *",
		"* * LW * *",
		"* * * * 15W",
		"* * * * 1#6",
		"* * * * 1#0",
		"* * * * 1-5L",
		"1#2 * * * *",
		"5L * * * *",
		"* * * * 256",
		"50-59/210 * * * *",
	}
	for text in invalid {
		_, ok := parse(text)
		testing.expectf(t, !ok, "%q should be rejected", text)
	}
}

@(test)
every_five_minutes_in_utc :: proc(t: ^testing.T) {
	start := utc_ms(2026, 1, 1, 0, 0)
	testing.expect_value(t, next_utc(t, "*/5 * * * *", start), utc_ms(2026, 1, 1, 0, 5))
	testing.expect_value(t, next_utc(t, "*/5 * * * *", start + 150_000), utc_ms(2026, 1, 1, 0, 5))
	testing.expect_value(t, next_utc(t, "*/5 * * * *", utc_ms(2026, 1, 1, 0, 5) - 1), utc_ms(2026, 1, 1, 0, 5))
	testing.expect_value(t, next_utc(t, "*/5 * * * *", utc_ms(2026, 12, 31, 23, 58)), utc_ms(2027, 1, 1, 0, 0))
	testing.expect_value(t, next_utc(t, "* * * * *", start + 59_999), utc_ms(2026, 1, 1, 0, 1))
}

@(test)
weekdays_only :: proc(t: ^testing.T) {
	friday_after_nine := utc_ms(2026, 1, 2, 10, 0)
	testing.expect_value(t, next_utc(t, "0 9 * * MON-FRI", friday_after_nine), utc_ms(2026, 1, 5, 9, 0))
	testing.expect_value(t, next_utc(t, "0 9 * * 1-5", utc_ms(2026, 1, 5, 8, 59)), utc_ms(2026, 1, 5, 9, 0))
}

@(test)
last_day_of_month :: proc(t: ^testing.T) {
	testing.expect_value(t, next_utc(t, "0 0 L * *", utc_ms(2026, 2, 10, 0, 0)), utc_ms(2026, 2, 28, 0, 0))
	testing.expect_value(t, next_utc(t, "0 0 L * *", utc_ms(2028, 2, 10, 0, 0)), utc_ms(2028, 2, 29, 0, 0))
	testing.expect_value(t, next_utc(t, "30 23 L * *", utc_ms(2026, 4, 30, 23, 30)), utc_ms(2026, 5, 31, 23, 30))
}

@(test)
nth_last_and_nearest_weekdays :: proc(t: ^testing.T) {
	testing.expect_value(t, next_utc(t, "0 0 * * 1#1", utc_ms(2026, 1, 1, 0, 0)), utc_ms(2026, 1, 5, 0, 0))
	testing.expect_value(t, next_utc(t, "0 0 * * FRIL", utc_ms(2026, 1, 1, 0, 0)), utc_ms(2026, 1, 30, 0, 0))
	testing.expect_value(t, next_utc(t, "0 0 15W * *", utc_ms(2026, 2, 1, 0, 0)), utc_ms(2026, 2, 16, 0, 0))
	testing.expect_value(t, next_utc(t, "0 0 * * 0#5", utc_ms(2026, 1, 1, 0, 0)), utc_ms(2026, 3, 29, 0, 0))
}

@(test)
day_of_month_or_day_of_week :: proc(t: ^testing.T) {
	sunday := utc_ms(2026, 2, 1, 0, 0)
	testing.expect_value(t, next_utc(t, "0 0 13 * 5", sunday), utc_ms(2026, 2, 6, 0, 0))
	testing.expect_value(t, next_utc(t, "0 0 13 * *", sunday), utc_ms(2026, 2, 13, 0, 0))
	testing.expect_value(t, next_utc(t, "0 0 * * 5", sunday), utc_ms(2026, 2, 6, 0, 0))
	testing.expect_value(t, next_utc(t, "0 0 */1 * 3", sunday), utc_ms(2026, 2, 2, 0, 0))
}

@(test)
unmatchable_is_bounded :: proc(t: ^testing.T) {
	zone, _ := load_zone("UTC")
	never := []string{"0 0 30 2 *", "0 0 31 4,6,9,11 *", "L * * * *", "0 0 * * L"}
	for text in never {
		expression, ok := parse(text)
		testing.expectf(t, ok, "%q should parse", text)
		started := time.tick_now()
		_, fired := next_after(&expression, &zone, utc_ms(2026, 1, 1, 0, 0))
		testing.expectf(t, !fired, "%q should never fire", text)
		testing.expectf(t, time.tick_since(started) < 100 * time.Millisecond, "%q search was slow", text)
	}

	leap, leap_ok := parse("0 0 29 2 *")
	testing.expect(t, leap_ok)
	fire, fired := next_after(&leap, &zone, utc_ms(2026, 3, 1, 0, 0))
	testing.expect(t, fired)
	testing.expect_value(t, fire, utc_ms(2028, 2, 29, 0, 0))
}

@(test)
non_utc_zone :: proc(t: ^testing.T) {
	new_york, ok := zone_or_skip(t, "America/New_York")
	if !ok {
		return
	}
	defer destroy_zone(&new_york)

	expression, _ := parse("0 9 * * *")
	summer, summer_ok := next_after(&expression, &new_york, utc_ms(2026, 6, 1, 0, 0))
	testing.expect(t, summer_ok)
	testing.expect_value(t, summer, utc_ms(2026, 6, 1, 13, 0))
	winter, winter_ok := next_after(&expression, &new_york, utc_ms(2026, 12, 1, 0, 0))
	testing.expect(t, winter_ok)
	testing.expect_value(t, winter, utc_ms(2026, 12, 1, 14, 0))

	kolkata, kolkata_ok := zone_or_skip(t, "Asia/Kolkata")
	if !kolkata_ok {
		return
	}
	defer destroy_zone(&kolkata)
	india, india_ok := next_after(&expression, &kolkata, utc_ms(2026, 6, 1, 0, 0))
	testing.expect(t, india_ok)
	testing.expect_value(t, india, utc_ms(2026, 6, 1, 3, 30))
}

@(test)
spring_forward_gap_is_skipped :: proc(t: ^testing.T) {
	zone, ok := zone_or_skip(t, "America/New_York")
	if !ok {
		return
	}
	defer destroy_zone(&zone)

	daily, _ := parse("30 2 * * *")
	fire, fired := next_after(&daily, &zone, utc_ms(2026, 3, 7, 12, 0))
	testing.expect(t, fired)
	testing.expect_value(t, fire, utc_ms(2026, 3, 9, 6, 30))

	quarter, _ := parse("*/15 * * * *")
	fire, fired = next_after(&quarter, &zone, utc_ms(2026, 3, 8, 6, 45))
	testing.expect(t, fired)
	testing.expect_value(t, fire, utc_ms(2026, 3, 8, 7, 0))

	future, future_ok := next_after(&daily, &zone, utc_ms(2040, 3, 10, 12, 0))
	testing.expect(t, future_ok)
	testing.expect_value(t, future, utc_ms(2040, 3, 12, 6, 30))
}

@(test)
fall_back_overlap_fires_once_at_the_earlier_instant :: proc(t: ^testing.T) {
	zone, ok := zone_or_skip(t, "America/New_York")
	if !ok {
		return
	}
	defer destroy_zone(&zone)

	daily, _ := parse("30 1 * * *")
	first, first_ok := next_after(&daily, &zone, utc_ms(2026, 11, 1, 4, 0))
	testing.expect(t, first_ok)
	testing.expect_value(t, first, utc_ms(2026, 11, 1, 5, 30))
	second, second_ok := next_after(&daily, &zone, first)
	testing.expect(t, second_ok)
	testing.expect_value(t, second, utc_ms(2026, 11, 2, 6, 30))

	from_repeat, repeat_ok := next_after(&daily, &zone, utc_ms(2026, 11, 1, 6, 10))
	testing.expect(t, repeat_ok)
	testing.expect_value(t, from_repeat, utc_ms(2026, 11, 2, 6, 30))

	future, future_ok := next_after(&daily, &zone, utc_ms(2040, 11, 4, 4, 0))
	testing.expect(t, future_ok)
	testing.expect_value(t, future, utc_ms(2040, 11, 4, 5, 30))
}

@(test)
posix_rule_beyond_tzdata_records :: proc(t: ^testing.T) {
	zone, ok := zone_or_skip(t, "America/New_York")
	if !ok {
		return
	}
	defer destroy_zone(&zone)

	noon, _ := parse("0 12 * * *")
	standard, standard_ok := next_after(&noon, &zone, utc_ms(2040, 3, 10, 0, 0))
	testing.expect(t, standard_ok)
	testing.expect_value(t, standard, utc_ms(2040, 3, 10, 17, 0))
	daylight, daylight_ok := next_after(&noon, &zone, standard)
	testing.expect(t, daylight_ok)
	testing.expect_value(t, daylight, utc_ms(2040, 3, 11, 16, 0))
}

@(test)
southern_hemisphere_zone :: proc(t: ^testing.T) {
	zone, ok := zone_or_skip(t, "Australia/Sydney")
	if !ok {
		return
	}
	defer destroy_zone(&zone)

	daily, _ := parse("30 2 * * *")
	gap, gap_ok := next_after(&daily, &zone, utc_ms(2026, 10, 3, 12, 0))
	testing.expect(t, gap_ok)
	testing.expect_value(t, gap, utc_ms(2026, 10, 4, 15, 30))

	overlap, overlap_ok := next_after(&daily, &zone, utc_ms(2026, 4, 4, 12, 0))
	testing.expect(t, overlap_ok)
	testing.expect_value(t, overlap, utc_ms(2026, 4, 4, 15, 30))
}

@(test)
zone_names :: proc(t: ^testing.T) {
	utc, ok := load_zone("UTC")
	testing.expect(t, ok)
	testing.expect(t, utc.region == nil)
	destroy_zone(&utc)

	rejected := []string{"", "local", "../../etc/passwd", "/etc/localtime", "America//New_York", "America/./New_York", "Not/A_Zone"}
	for name in rejected {
		zone, loaded := load_zone(name)
		testing.expectf(t, !loaded, "%q should not load", name)
		destroy_zone(&zone)
	}
}

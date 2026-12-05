package cron

import "base:intrinsics"
import "base:runtime"
import "core:strings"
import "core:time/datetime"
import "core:time/timezone"
import "core:unicode"
import "core:unicode/utf8"

Expression :: struct {
	minutes:          bit_set[0 ..< 64;u64],
	hours:            bit_set[0 ..< 32;u32],
	days:             bit_set[0 ..< 32;u32],
	nearest_weekdays: bit_set[0 ..< 32;u32],
	months:           bit_set[0 ..< 16;u16],
	weekdays:         bit_set[0 ..< 8;u8],
	nth_weekdays:     [5]bit_set[0 ..< 8;u8],
	last_weekdays:    bit_set[0 ..< 8;u8],
	last_day:         bool,
	any_day:          bool,
	any_weekday:      bool,
}

Zone :: struct {
	region:    ^datetime.TZ_Region,
	allocator: runtime.Allocator,
}

@(private)
UNIX_EPOCH_ORDINAL :: datetime.Ordinal(719_163)

@(private)
SEARCH_DAYS :: 5 * 366

@(private)
MIN_UNIX_MS :: i64(-62_135_596_800_000)

@(private)
MAX_UNIX_MS :: i64(253_402_300_799_999)

@(private)
STACK_TEXT :: 256

@(private)
Mark :: enum u8 {
	All,
	Nth_1,
	Nth_2,
	Nth_3,
	Nth_4,
	Nth_5,
	Last,
	Nearest,
}

@(private)
Component :: struct {
	all:           u64,
	nth:           [5]u64,
	last:          u64,
	nearest:       u64,
	last_enabled:  bool,
	min:           u8,
	max:           u8,
	allow_nth:     bool,
	allow_nearest: bool,
}

@(private)
Replacement :: struct {
	needle: string,
	value:  string,
}

@(private)
NAME_REPLACEMENTS :: [?]Replacement {
	{"-sun", "-7"},
	{"sun", "0"},
	{"mon", "1"},
	{"tue", "2"},
	{"wed", "3"},
	{"thu", "4"},
	{"fri", "5"},
	{"sat", "6"},
	{"jan", "1"},
	{"feb", "2"},
	{"mar", "3"},
	{"apr", "4"},
	{"may", "5"},
	{"jun", "6"},
	{"jul", "7"},
	{"aug", "8"},
	{"sep", "9"},
	{"oct", "10"},
	{"nov", "11"},
	{"dec", "12"},
}

@(private)
Cursor :: struct {
	year:   i64,
	month:  int,
	day:    int,
	hour:   int,
	minute: int,
}

parse :: proc(text: string) -> (expression: Expression, ok: bool) {
	stack: [STACK_TEXT]u8
	buffer := stack[:len(text)] if len(text) <= STACK_TEXT else make([]u8, len(text))
	defer if len(text) > STACK_TEXT {
		delete(buffer)
	}

	copy(buffer, text)
	for &ch in buffer {
		switch ch {
		case 'A' ..= 'Z':
			ch += 'a' - 'A'
		case '?':
			ch = '*'
		}
	}
	normalized := buffer[:]
	for replacement in NAME_REPLACEMENTS {
		normalized = replace_in_place(normalized, replacement.needle, replacement.value)
	}

	fields: [5]string
	if split_fields(string(normalized), &fields) != 5 {
		return
	}

	minutes := Component{min = 0, max = 59}
	hours := Component{min = 0, max = 23}
	days := Component{min = 1, max = 31, allow_nearest = true}
	months := Component{min = 1, max = 12}
	weekdays := Component{min = 0, max = 7, allow_nth = true}

	parse_component(&minutes, fields[0]) or_return
	parse_component(&hours, fields[1]) or_return
	parse_component(&days, fields[2]) or_return
	parse_component(&months, fields[3]) or_return
	parse_component(&weekdays, fields[4]) or_return

	SUNDAY_HIGH :: u64(1) << 7
	if weekdays.all & SUNDAY_HIGH != 0 {
		weekdays.all = (weekdays.all &~ SUNDAY_HIGH) | 1
	}
	for &mask in weekdays.nth {
		if mask & SUNDAY_HIGH != 0 {
			mask = (mask &~ SUNDAY_HIGH) | 1
		}
	}

	expression.minutes = transmute(bit_set[0 ..< 64;u64])minutes.all
	expression.hours = transmute(bit_set[0 ..< 32;u32])u32(hours.all)
	expression.days = transmute(bit_set[0 ..< 32;u32])u32(days.all)
	expression.nearest_weekdays = transmute(bit_set[0 ..< 32;u32])u32(days.nearest)
	expression.months = transmute(bit_set[0 ..< 16;u16])u16(months.all)
	expression.weekdays = transmute(bit_set[0 ..< 8;u8])u8(weekdays.all)
	for mask, index in weekdays.nth {
		expression.nth_weekdays[index] = transmute(bit_set[0 ..< 8;u8])u8(mask)
	}
	expression.last_weekdays = transmute(bit_set[0 ..< 8;u8])u8(weekdays.last)
	expression.last_day = days.last_enabled
	expression.any_day = fields[2] == "*"
	expression.any_weekday = fields[4] == "*"
	return expression, true
}

load_zone :: proc(name: string, allocator := context.allocator) -> (zone: Zone, ok: bool) {
	zone.allocator = allocator
	if name == "UTC" {
		return zone, true
	}
	valid_zone_name(name) or_return
	zone.region = timezone.region_load(name, allocator) or_return
	return zone, true
}

destroy_zone :: proc(zone: ^Zone) {
	if zone == nil || zone.region == nil {
		return
	}
	timezone.region_destroy(zone.region, zone.allocator)
	zone.region = nil
}

next_after :: proc(expression: ^Expression, zone: ^Zone, after_ms: i64) -> (fire_ms: i64, ok: bool) {
	if expression == nil || zone == nil {
		return
	}
	if expression.minutes == {} || expression.hours == {} || expression.months == {} {
		return
	}
	if after_ms < MIN_UNIX_MS || after_ms > MAX_UNIX_MS {
		return
	}

	after_seconds := floor_div(after_ms, 1000)
	local_minutes := floor_div(after_seconds + zone_offset(zone, after_seconds), 60) + 1
	cursor := cursor_from_minutes(local_minutes)
	limit := cursor_ordinal(cursor) + SEARCH_DAYS

	for {
		find_match(expression, &cursor, limit) or_return
		local_seconds := (cursor_ordinal(cursor) - UNIX_EPOCH_ORDINAL) * 86_400 + i64(cursor.hour) * 3_600 + i64(cursor.minute) * 60
		if instant, exists := resolve_local(zone, local_seconds); exists && instant * 1000 > after_ms {
			return instant * 1000, true
		}
		step_minute(&cursor)
	}
}

@(private)
replace_in_place :: proc(buffer: []u8, needle, value: string) -> []u8 {
	write := 0
	read := 0
	for read < len(buffer) {
		if read + len(needle) <= len(buffer) && string(buffer[read:read + len(needle)]) == needle {
			copy(buffer[write:], value)
			write += len(value)
			read += len(needle)
		} else {
			buffer[write] = buffer[read]
			write += 1
			read += 1
		}
	}
	return buffer[:write]
}

@(private)
split_fields :: proc(text: string, fields: ^[5]string) -> (count: int) {
	start := -1
	index := 0
	for index < len(text) {
		r, width := utf8.decode_rune_in_string(text[index:])
		if unicode.is_white_space(r) {
			if start >= 0 {
				if count < 5 {
					fields[count] = text[start:index]
				}
				count += 1
				start = -1
			}
		} else if start < 0 {
			start = index
		}
		index += width
	}
	if start >= 0 {
		if count < 5 {
			fields[count] = text[start:]
		}
		count += 1
	}
	return
}

@(private)
parse_u8 :: proc(text: string) -> (value: u8, ok: bool) {
	digits := text
	if len(digits) > 0 && digits[0] == '+' {
		digits = digits[1:]
	}
	if len(digits) == 0 {
		return
	}
	total := 0
	for ch in transmute([]u8)digits {
		if ch < '0' || ch > '9' {
			return
		}
		total = total * 10 + int(ch - '0')
		if total > 255 {
			return
		}
	}
	return u8(total), true
}

@(private)
mark_for :: proc(text: string) -> (mark: Mark, ok: bool) {
	if strings.has_suffix(text, "l") {
		return .Last, true
	}
	hash := strings.index_byte(text, '#')
	if hash < 0 {
		return .All, true
	}
	nth := parse_u8(text[hash + 1:]) or_return
	if nth < 1 || nth > 5 {
		return
	}
	return Mark(u8(Mark.Nth_1) + nth - 1), true
}

@(private)
strip_nth :: proc(text: string) -> string {
	hash := strings.index_byte(text, '#')
	return text if hash < 0 else text[:hash]
}

@(private)
set_mark :: proc(component: ^Component, position: u8, mark: Mark) -> bool {
	if position < component.min || position > component.max {
		return false
	}
	bit := u64(1) << position
	switch mark {
	case .All:
		component.all |= bit
	case .Nth_1, .Nth_2, .Nth_3, .Nth_4, .Nth_5:
		if !component.allow_nth {
			return false
		}
		component.nth[int(mark) - int(Mark.Nth_1)] |= bit
	case .Last:
		component.last |= bit
	case .Nearest:
		if !component.allow_nearest {
			return false
		}
		component.nearest |= bit
	}
	return true
}

@(private)
parse_component :: proc(component: ^Component, field: string) -> bool {
	if field == "*" {
		for value in component.min ..= component.max {
			set_mark(component, value, .All) or_return
		}
		return true
	}

	rest := field
	for part in strings.split_iterator(&rest, ",") {
		if part == "" {
			continue
		}
		switch {
		case strings.contains_rune(part, '/'):
			parse_step(component, part) or_return
		case strings.contains_rune(part, '-'):
			parse_range(component, part) or_return
		case strings.contains_rune(part, 'w'):
			parse_nearest(component, part) or_return
		case part == "l":
			component.last_enabled = true
		case:
			parse_number(component, part) or_return
		}
	}
	return true
}

@(private)
parse_step :: proc(component: ^Component, part: string) -> bool {
	mark := mark_for(part) or_return
	clean := strip_nth(part)
	slash := strings.index_byte(clean, '/')
	if slash < 0 {
		return false
	}
	range_text := clean[:slash]
	step_text := clean[slash + 1:]
	if strings.contains_rune(step_text, '/') {
		return false
	}
	step := parse_u8(step_text) or_return
	if step == 0 {
		return false
	}

	start, end: u8
	switch {
	case range_text == "*":
		start, end = component.min, component.max
	case strings.contains_rune(range_text, '-'):
		dash := strings.index_byte(range_text, '-')
		if strings.contains_rune(range_text[dash + 1:], '-') {
			return false
		}
		start = parse_u8(range_text[:dash]) or_return
		end = parse_u8(range_text[dash + 1:]) or_return
	case:
		start = parse_u8(range_text) or_return
		end = component.max
	}
	if start < component.min || end > component.max || start > end {
		return false
	}

	value := int(start)
	for value <= int(end) {
		set_mark(component, u8(value), mark) or_return
		value += int(step)
		if value > 255 {
			return false
		}
	}
	return true
}

@(private)
parse_range :: proc(component: ^Component, part: string) -> bool {
	mark := mark_for(part) or_return
	clean := strip_nth(part)
	dash := strings.index_byte(clean, '-')
	if dash < 0 || strings.contains_rune(clean[dash + 1:], '-') {
		return false
	}
	start := parse_u8(clean[:dash]) or_return
	end := parse_u8(clean[dash + 1:]) or_return
	if start > end || start < component.min || end > component.max {
		return false
	}
	for value in start ..= end {
		set_mark(component, value, mark) or_return
	}
	return true
}

@(private)
parse_nearest :: proc(component: ^Component, part: string) -> bool {
	day := parse_u8(part[:strings.index_byte(part, 'w')]) or_return
	if day < component.min || day > component.max {
		return false
	}
	return set_mark(component, day, .Nearest)
}

@(private)
parse_number :: proc(component: ^Component, part: string) -> bool {
	has_hash := strings.contains_rune(part, '#')
	ends_last := strings.has_suffix(part, "l")
	rewrite := ends_last && !has_hash
	if (rewrite || has_hash || strings.contains_rune(part, 'l')) && !component.allow_nth {
		return false
	}

	mark: Mark
	value_text: string
	if rewrite {
		mark = .Last
		value_text = part[:strings.index_byte(part, 'l')]
	} else {
		mark = mark_for(part) or_return
		value_text = strip_nth(part)
	}
	value := parse_u8(value_text) or_return
	if value < component.min || value > component.max {
		return false
	}
	return set_mark(component, value, mark)
}

@(private)
valid_zone_name :: proc(name: string) -> bool {
	if len(name) == 0 || len(name) > 128 || name == "local" {
		return false
	}
	rest := name
	for segment in strings.split_iterator(&rest, "/") {
		if segment == "" {
			return false
		}
		for ch in transmute([]u8)segment {
			switch ch {
			case 'a' ..= 'z', 'A' ..= 'Z', '0' ..= '9', '_', '+', '-':
			case:
				return false
			}
		}
	}
	return true
}

@(private)
floor_div :: proc "contextless" (value, divisor: i64) -> i64 {
	quotient := value / divisor
	if (value % divisor != 0) && ((value < 0) != (divisor < 0)) {
		quotient -= 1
	}
	return quotient
}

@(private)
ordinal_of :: proc "contextless" (year: i64, month, day: int) -> datetime.Ordinal {
	return datetime.unsafe_date_to_ordinal(datetime.Date{year, i8(month), i8(day)})
}

@(private)
days_in_month :: proc "contextless" (year: i64, month: int) -> int {
	days, _ := datetime.last_day_of_month(year, i8(month))
	return int(days)
}

@(private)
weekday_of :: proc "contextless" (ordinal: datetime.Ordinal) -> int {
	return int(datetime.day_of_week(ordinal))
}

@(private)
cursor_from_minutes :: proc "contextless" (minutes: i64) -> Cursor {
	days := floor_div(minutes, 1_440)
	minute_of_day := int(minutes - days * 1_440)
	date := datetime.unsafe_ordinal_to_date(UNIX_EPOCH_ORDINAL + days)
	return Cursor{year = date.year, month = int(date.month), day = int(date.day), hour = minute_of_day / 60, minute = minute_of_day % 60}
}

@(private)
cursor_ordinal :: proc "contextless" (cursor: Cursor) -> datetime.Ordinal {
	return ordinal_of(cursor.year, cursor.month, cursor.day)
}

@(private)
next_in :: proc "contextless" (set: u64, from: int) -> (value: int, ok: bool) {
	if from >= 64 {
		return
	}
	remaining := set & (~u64(0) << uint(from))
	if remaining == 0 {
		return
	}
	return int(intrinsics.count_trailing_zeros(remaining)), true
}

@(private)
advance_day :: proc "contextless" (cursor: ^Cursor) {
	cursor.hour = 0
	cursor.minute = 0
	cursor.day += 1
	if cursor.day > days_in_month(cursor.year, cursor.month) {
		cursor.day = 1
		cursor.month += 1
		if cursor.month > 12 {
			cursor.month = 1
			cursor.year += 1
		}
	}
}

@(private)
step_minute :: proc "contextless" (cursor: ^Cursor) {
	cursor.minute += 1
	if cursor.minute < 60 {
		return
	}
	cursor.minute = 0
	cursor.hour += 1
	if cursor.hour > 23 {
		advance_day(cursor)
	}
}

@(private)
advance_month :: proc "contextless" (expression: ^Expression, cursor: ^Cursor) {
	cursor.day = 1
	cursor.hour = 0
	cursor.minute = 0
	for _ in 0 ..< 12 {
		cursor.month += 1
		if cursor.month > 12 {
			cursor.month = 1
			cursor.year += 1
		}
		if cursor.month in expression.months {
			return
		}
	}
}

@(private)
find_match :: proc "contextless" (expression: ^Expression, cursor: ^Cursor, limit: datetime.Ordinal) -> bool {
	minutes := transmute(u64)expression.minutes
	hours := u64(transmute(u32)expression.hours)
	for {
		ordinal := cursor_ordinal(cursor^)
		if ordinal > limit {
			return false
		}
		if cursor.month not_in expression.months {
			advance_month(expression, cursor)
			continue
		}
		if !day_matches(expression, cursor.year, cursor.month, cursor.day, ordinal) {
			advance_day(cursor)
			continue
		}
		hour, hour_found := next_in(hours, cursor.hour)
		if !hour_found {
			advance_day(cursor)
			continue
		}
		if hour != cursor.hour {
			cursor.hour = hour
			cursor.minute = 0
		}
		minute, minute_found := next_in(minutes, cursor.minute)
		if !minute_found {
			cursor.minute = 59
			step_minute(cursor)
			continue
		}
		cursor.minute = minute
		return true
	}
}

@(private)
day_matches :: proc "contextless" (expression: ^Expression, year: i64, month, day: int, ordinal: datetime.Ordinal) -> bool {
	last := days_in_month(year, month)
	weekday := weekday_of(ordinal)

	dom := day in expression.days || (expression.last_day && day == last) || nearest_matches(expression, year, month, day, weekday, last)
	dow := weekday in expression.weekdays || weekday in expression.nth_weekdays[(day - 1) / 7] || (weekday in expression.last_weekdays && day + 7 > last)

	if (dom && expression.any_weekday) || (dow && expression.any_day) {
		return true
	}
	if !expression.any_day && !expression.any_weekday {
		return dom || dow
	}
	return false
}

@(private)
nearest_matches :: proc "contextless" (expression: ^Expression, year: i64, month, day, weekday, last: int) -> bool {
	if weekday == 0 || weekday == 6 {
		return false
	}
	if day in expression.nearest_weekdays {
		return true
	}
	if weekday == 1 {
		previous := day - 1
		if previous == 0 {
			previous = days_in_month(year - 1, 12) if month == 1 else days_in_month(year, month - 1)
		}
		if previous in expression.nearest_weekdays {
			return true
		}
	}
	if weekday == 5 {
		following := day + 1 if day < last else 1
		if following in expression.nearest_weekdays {
			return true
		}
	}
	return false
}

@(private)
zone_offset :: proc "contextless" (zone: ^Zone, unix_seconds: i64) -> i64 {
	region := zone.region
	if region == nil {
		return 0
	}
	records := region.records
	if len(records) == 0 || unix_seconds >= records[len(records) - 1].time {
		return rule_offset(region.rrule, unix_seconds)
	}
	low, high := 0, len(records)
	for low < high {
		middle := int(uint(low + high) >> 1)
		if records[middle].time <= unix_seconds {
			low = middle + 1
		} else {
			high = middle
		}
	}
	return records[max(low - 1, 0)].utc_offset
}

@(private)
rule_offset :: proc "contextless" (rule: datetime.TZ_RRule, unix_seconds: i64) -> i64 {
	if !rule.has_dst {
		return rule.std_offset
	}
	year := datetime.unsafe_ordinal_to_date(UNIX_EPOCH_ORDINAL + floor_div(unix_seconds, 86_400)).year
	dst_begins := transition_local_seconds(year, rule.std_date) - rule.std_offset
	dst_ends := transition_local_seconds(year, rule.dst_date) - rule.dst_offset
	in_dst: bool
	if dst_begins < dst_ends {
		in_dst = dst_begins <= unix_seconds && unix_seconds < dst_ends
	} else {
		in_dst = !(dst_ends <= unix_seconds && unix_seconds < dst_begins)
	}
	return rule.dst_offset if in_dst else rule.std_offset
}

@(private)
transition_local_seconds :: proc "contextless" (year: i64, date: datetime.TZ_Transition_Date) -> i64 {
	if date.type == .Month_Week_Day {
		month := int(date.month)
		first := ordinal_of(year, month, 1)
		day := 1 + (int(date.day) - weekday_of(first) + 7) % 7 + 7 * (int(date.week) - 1)
		last := days_in_month(year, month)
		for day > last {
			day -= 7
		}
		return (first + i64(day) - 1 - UNIX_EPOCH_ORDINAL) * 86_400 + date.time
	}
	day_index := i64(date.day)
	if date.type == .No_Leap {
		day_index -= 1
		if datetime.is_leap_year(year) && date.day >= 60 {
			day_index += 1
		}
	}
	return (ordinal_of(year, 1, 1) + day_index - UNIX_EPOCH_ORDINAL) * 86_400 + date.time
}

@(private)
resolve_local :: proc "contextless" (zone: ^Zone, local_seconds: i64) -> (unix_seconds: i64, ok: bool) {
	if zone.region == nil {
		return local_seconds, true
	}
	probes := [3]i64{local_seconds - 86_400, local_seconds, local_seconds + 86_400}
	for probe in probes {
		offset := zone_offset(zone, probe)
		candidate := local_seconds - offset
		if zone_offset(zone, candidate) == offset && (!ok || candidate < unix_seconds) {
			unix_seconds = candidate
			ok = true
		}
	}
	return
}

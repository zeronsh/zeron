package counter

import "libs:rivet"

Counter :: struct {}

Increment :: struct {
	amount: i64,
}

Count_Changed :: struct {
	count: i64,
}

actor :: rivet.Actor(Counter, rivet.None, rivet.None){name = "counter"}

increment :: rivet.Action(Counter, Increment, i64){name = "increment"}
get_count :: rivet.Action(Counter, rivet.None, i64){name = "getCount"}
reset :: rivet.Action(Counter, rivet.None, i64){name = "reset"}

count_changed :: rivet.Event(Counter, Count_Changed){name = "countChanged"}

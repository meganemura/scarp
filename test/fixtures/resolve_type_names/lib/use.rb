book = Shelf::Book.new
book.title.foo
book.pages.foo
book.shelf.pages + ""
Shelf::Book.find(1).foo

Desk.count.foo
Desk.lamp.watts
Desk.lamp.foo

Chair.new.legs.foo
Chair.new.desk.foo
Stool.new.legs.foo
Bench.new.seats.foo
Sofa.new.seats.foo

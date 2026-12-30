# Narrowing of instance variables

Steep keeps an instance variable at the type of its signature at every read.
With `@user: User?`, it refuses the read below, since another method may write the variable between the test and the read:

```ruby
def title
  return unless @user
  @user.name # Type `(::User | nil)` does not have method `name`
end
```

`scarp check --narrow-ivars` reads the project's Ruby files to find out whether something in between may write `@user`.
Nothing does here, so the read is accepted.
The flag is an answer of Scarp's own. A check without it reports what Steep reports.

## What narrows

- A test, in each form that narrows a local: `if @user`, `return unless @user`, `raise if @user.nil?`, `@user && @user.name`, `@user&.name`, `case @user`, `@user.is_a?(Admin)`.
- A write: behind `@user = User.new`, and behind `@user ||= User.new`, the variable has the parts of its declared type that hold the value.

A narrowing takes nil and false out of the declared type, or leaves the class that the test asked for.
Where a test says that the variable is nil, it keeps its declared type.

## What ends it

The variable has its declared type again behind code that may write it:

- another write, on any way through a branch, a loop, a `rescue`, an `ensure`, or the right side of an `||=`
- a call on self of a method that writes it, itself or through the methods it calls, with `super`, `send`, setters, and `instance_variable_set`
- a call on self of a method that no class of `self` defines in the project's files, where the class has a callback, a kept or lazy block, or a method that Ruby calls by itself (`to_s`, `==`, `method_missing`, `initialize_copy`) or that a library's class above it declares (`visit_module_node` of a `Prism::Visitor`) that writes it
- a call that hands `self` to a library, or to a value whose class the text does not show, which may call any method of the object, also as `Reader.new(handler: self)`
- a call on another object of a method whose name is one of the project's that writes it, itself or through the methods it calls: that object may hold this one
- a call on another object of a method that Scarp does not know to run no block, where the class gave a block that writes the variable to something that may keep it: `@socket.puts("hi")` may run the block of `@socket.on(:close) { @user = nil }`
- a call of a block that the method was given, or a `yield`. In a class with an `around_*` callback it may run any method of the object
- `to_s` in a string, `===` of a `when`, and the like, where the object may be `self`

A block starts with the declared type of each variable that the block itself writes.
A block that its method may keep and run later starts with the declared type of each variable that any other method writes too.
Scarp knows the methods of Ruby and Rails that run their block at once by a list of names.
A variable that a block of a thread writes is never narrowed.

Scarp looks for a method by its name. Two classes that have nothing to do with each other do not count for each other's variables, by the ancestors in the signatures and by each `include`, `extend`, and `prepend` in the files.

`[].first` is typed as an element though it may give nil. A variable that such a value was written to, also through a local, keeps nil in its type.

## What it takes for granted

- The Ruby files that the Steepfile checks hold every write of the variables. Code in a file that no target checks, or in a gem, counts for nothing.
- A signature that says a method or a variable holds no nil is right, but for the methods of Ruby that RBS marks with `%a{implicitly-returns-nil}`.
- An argument is what the signature of the parameter says. `assign(users.first)` may hand a nil to a parameter of type `User`, and the checker does not say so for a local either.
- A library calls a method of a class of the project by itself only where the library's signatures declare the method, or a macro of the class names it, or Ruby itself calls it. So `validates_with OwnerValidator` is not seen, where the validator writes on the record.
- Code that a library or a thread runs by itself, in a class that has nothing to do with this one, writes on this object only where a class of this one hands `self` on, or gives a block. `ObjectSpace` finds none.
- `self` that a call hands on stands in the call, also in a list, a hash, or a keyword of it. `options = { order: self }`, then `export(**options)`, is not seen.
- `initialize` of a library's class that is handed `self`, through a class of the project below it, writes nothing on it.
- An enumerator that runs its block later (`lazy`, `Enumerator.new`) is made in the class that uses it. `next` on an enumerator does not stop a method of the object halfway.
- A method is not called again on the same object while a block that it gave to be kept still waits.
- Threads that write a variable are made in the project's files with `Thread`, `Ractor`, or `Concurrent`, or by a method named `async`, `post`, or `add_observer`. A thread of a class below `Thread` is not seen.
- A mixin is written with a constant: `C.send(:include, M)` is not seen.

## Known misses

A sixth review found these, and they are not repaired. In each, Ruby finds nil at a read that the flag accepts.

- A callback of this class that another record runs, through a method whose name Scarp does not know to save: `line.destroy!`, `line.increment!(:qty)`, or `line.shipped!` with `belongs_to :order, touch: true`, where the order has `after_touch :forget`. `line.destroy` is seen.
- `send(:instance_variable_set, :@user, nil)`, `send(:remove_instance_variable, :@user)`, and `public_send(:update, user: nil)`. Without the `send` each is seen.
- A block called as `@on_tick[1]`. `@on_tick.call(1)` and `@on_tick.(1)` are seen.
- A template in a string that calls a writer: `ERB.new(TEXT).result(binding)`.

Each review before it found forms of its own, so the list is not complete.

# `super` in a block of a class body, outside any method: Steep's
# `method_context!` raises for some forms and not for others.
class Probe
  define_method(:run) { super() }
  define_method(:stop) { super(1, :now) }
  define_method(:pause) { super() { 1 } }
  define_method(:resume) { super }
  define_method(:reset) { super { 2 } }
  define_method(:skip) { super(&nil) }
end

super()

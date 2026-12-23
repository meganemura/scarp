# Kernel gives each module of an intersection private methods such as `select` and `open`.
# Each `missing` shows the type the call before it has.
shelf = Shelf.new
shelf.class_first.select(:id).missing
shelf.module_first.select(:id).missing
shelf.class_first.open.missing
shelf.module_first.open.missing
shelf.class_first.page(1).missing
shelf.class_first.page(1).select(:id).missing
shelf.three.open.missing
shelf.three.count.missing
shelf.three.select(1)

# A method private in the class itself stays refused, and so does Kernel's own.
shelf.class_first.format
shelf.module_first.format
shelf.class_first.system("ls")

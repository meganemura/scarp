sql = "id = 1"
id = 1

[M1, M2, M3, M4, M5].each do |model|
  model.all.where.z
  model.all.where(id: 1).z
  model.all.where(id: 1, zork: 2).z
  model.all.where({ id: 1 }).z
  model.all.where({ "id" => 1 }).z
  model.all.where("id = ?", 3).z
  model.all.where(sql).z
  model.all.where(id).z
  model.all.where(*[1, 2]).z
  model.all.where(**{ id: 1 }).z
  model.all.pick(:a).z
  model.all.pick(1).z
  model.all.pick(1, 2, 3).z
  model.all.pick(nil).z
  model.all.pick(sql, at: 1).z
  model.all.pick("s") { |v| v.size }.z
  model.all.pick(id) { |v| v + 1 }.z
  model.all.pick(:a, 1).z
  model.all.pick(&nil).z
end

// Chapter 4, section 4.7: An encrypted field from the command line
rec = read(customers, 'C1001')
print 'read: ':rec.TAX_ID
rec.TAX_ID = 'DE-123456789'
write rec
print 'not reached'
end
